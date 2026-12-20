//! Project policy, project settings and approval requests (§7 "policies/version/hash,
//! approval_requests (action, target digest, owner, expires)"; CL-FR-01, CL-FR-10, CL-FR-34).
//!
//! The policy of a project is versioned and hashed: every change bumps the version, is kept as
//! a `policy` history document and is audited with its old and new values. Jobs and bundles
//! record the version and hash they were admitted under. Relaxing a gate never changes an
//! existing result: an unverified artifact stays unverified.
//!
//! Approval requests let a member ask for one explicit, expiring authorization bound to a
//! target digest: exporting an unverified mapping version (`compile-unverified`,
//! `bundle-unverified`) or accepting the contract weakenings of a mapping revision
//! (`loss-acceptance`). An expired, denied or foreign request never authorizes anything.
use crate::api::{
    Idem, Page, body, created, idem_begin, idem_release, load, not_revoked, page, project_with,
    revision_weakenings, save, scoped, who,
};
use crate::auth::{Perm, Principal, Role, require};
use crate::db::{new_id, now_ms};
use crate::problem::{ApiResult, Problem};
use crate::retention::RetentionPolicy;
use crate::state::St;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use serde::Deserialize;
use serde_json::{Map, Value, json};

/// Consent to model-backed suggestions (CL-FR-34: off by default, external opt-in).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiConsent {
    Off,
    /// A model provider operated within the deployment.
    Local,
    /// An external model provider (data leaves the deployment after redaction).
    External,
}

impl AiConsent {
    pub fn as_str(self) -> &'static str {
        match self {
            AiConsent::Off => "off",
            AiConsent::Local => "local",
            AiConsent::External => "external",
        }
    }

    /// A requested value: "off" | "local" | "external", or a legacy boolean (true = local).
    pub fn from_value(v: &Value) -> Option<AiConsent> {
        match v {
            Value::Bool(true) => Some(AiConsent::Local),
            Value::Bool(false) => Some(AiConsent::Off),
            Value::String(s) => match s.as_str() {
                "off" => Some(AiConsent::Off),
                "local" => Some(AiConsent::Local),
                "external" => Some(AiConsent::External),
                _ => None,
            },
            _ => None,
        }
    }
}

/// The AI consent of a project document: the one helper every model-backed feature reads.
/// Legacy boolean documents read as `local` (true) or `off` (false); anything unknown is off.
pub fn ai_consent(project: &Value) -> AiConsent {
    AiConsent::from_value(&project["aiConsent"]).unwrap_or(AiConsent::Off)
}

/// A project document as served: `aiConsent` always as "off" | "local" | "external" (legacy
/// boolean documents included) and the effective policy hash and version.
pub fn project_view(project: &Value) -> Value {
    let mut v = project.clone();
    v["aiConsent"] = json!(ai_consent(project).as_str());
    v["allowSelfApproval"] = json!(project["allowSelfApproval"] == json!(true));
    let policy = policy_of(project);
    v["policyVersion"] = policy["version"].clone();
    v["policyHash"] = policy["hash"].clone();
    v
}

fn stored(project: &Value) -> &Value {
    &project["policy"]
}

/// Compile and bundle export require a verified result unless explicitly overridden
/// (default true). When false, an explicit `allowUnverified` from a writer suffices.
pub fn require_verified(project: &Value) -> bool {
    stored(project)["requireVerified"].as_bool().unwrap_or(true)
}

/// Strict gate: no unverified export at all, whoever asks (default false).
pub fn strict_gate(project: &Value) -> bool {
    stored(project)["strictGate"].as_bool().unwrap_or(false)
}

/// Bundles must be signed, and verify only with a signature (default false on the server,
/// which signs only when it has a signing key).
pub fn require_signature(project: &Value) -> bool {
    stored(project)["requireSignature"]
        .as_bool()
        .unwrap_or(false)
}

/// Principals designated to review contract weakenings (empty: every Owner, Admin and
/// Reviewer of the project).
pub fn domain_reviewers(project: &Value) -> Vec<String> {
    stored(project)["domainReviewers"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

/// The retention periods of a project's policy (`policy.retention`), the only place they are
/// stored; absent fields read as the built-in periods (§17.3: evidence 30 days, raw material
/// 7 days, audit 90 days). Expiry applies them within the server's limits.
pub fn retention_of(project: &Value) -> RetentionPolicy {
    let r = &stored(project)["retention"];
    let d = RetentionPolicy::default();
    let days = |k: &str, d: u32| {
        r[k].as_u64()
            .map_or(d, |v| u32::try_from(v).unwrap_or(u32::MAX))
    };
    RetentionPolicy {
        evidence_days: days("evidenceDays", d.evidence_days),
        raw_days: days("rawDays", d.raw_days),
        audit_days: days("auditDays", d.audit_days),
    }
}

/// The policy fields of a project (everything the hash covers).
fn policy_body(project: &Value) -> Value {
    json!({
        "aiConsent": ai_consent(project).as_str(),
        "allowSelfApproval": project["allowSelfApproval"] == json!(true),
        "requireVerified": require_verified(project),
        "strictGate": strict_gate(project),
        "requireSignature": require_signature(project),
        "retention": retention_of(project),
        "domainReviewers": domain_reviewers(project),
    })
}

/// The effective policy of a project document with its version and hash.
pub fn policy_of(project: &Value) -> Value {
    let mut b = policy_body(project);
    b["version"] = json!(project["policyVersion"].as_u64().unwrap_or(1));
    b["hash"] = json!(contractlens_core::digest::digest_json(&policy_body(
        project
    )));
    b["updatedAt"] = project["policyUpdatedAt"].clone();
    b["updatedBy"] = project["policyUpdatedBy"].clone();
    b
}

/// Store the default policy (version 1) on a new project document, with the retention
/// periods this server gives new projects.
pub fn init_policy(project: &mut Value, retention: &RetentionPolicy) {
    project["policy"] = json!({
        "requireVerified": true, "strictGate": false, "requireSignature": false,
        "retention": retention, "domainReviewers": [],
    });
    project["policyVersion"] = json!(1);
    project["policyHash"] = json!(contractlens_core::digest::digest_json(&policy_body(
        project
    )));
}

/// Whether `p` may review contract weakenings in this project: an approver who is one of the
/// designated domain reviewers (or any approver when none are designated).
pub fn is_domain_reviewer(project: &Value, p: &Principal) -> bool {
    if p.local {
        return true;
    }
    if require(project, p, Perm::Approve).is_err() {
        return false;
    }
    let list = domain_reviewers(project);
    list.is_empty() || list.contains(&p.id)
}

/// Apply a validated set of policy changes: bump the version, store the history document and
/// audit the old and new values as `action`. Unchanged values are not a change (no new
/// version). Only the policy fields of the live document are written, so a legal hold or a
/// membership change made meanwhile is kept; a concurrent policy change is a conflict.
pub(crate) async fn change_policy(
    st: &St,
    p: &Principal,
    project: Value,
    changes: Map<String, Value>,
    action: &str,
) -> ApiResult<Value> {
    let pid = project["id"].as_str().unwrap_or("").to_string();
    let based_on = project["policyVersion"].as_u64().unwrap_or(1);
    let mut diff = Map::new();
    let mut stale = false;
    let updated = st
        .db
        .update("project", &pid, |project| {
            if project["policyVersion"].as_u64().unwrap_or(1) != based_on {
                stale = true;
                return false;
            }
            let before = policy_body(project);
            for (k, v) in &changes {
                match k.as_str() {
                    "aiConsent" | "allowSelfApproval" => project[k] = v.clone(),
                    _ => {
                        if !project["policy"].is_object() {
                            project["policy"] = json!({});
                        }
                        project["policy"][k] = v.clone();
                    }
                }
            }
            let after = policy_body(project);
            for (k, v) in after.as_object().into_iter().flatten() {
                if before[k] != *v {
                    diff.insert(k.clone(), json!({"from": before[k], "to": v}));
                }
            }
            if diff.is_empty() {
                return false;
            }
            project["policyVersion"] = json!(based_on + 1);
            project["policyHash"] = json!(contractlens_core::digest::digest_json(&after));
            project["policyUpdatedAt"] = json!(now_ms());
            project["policyUpdatedBy"] = json!(p.id);
            true
        })
        .await
        .map_err(Problem::internal)?;
    if stale {
        return Err(Problem::conflict(
            "the policy changed meanwhile; reload and retry",
        ));
    }
    let Some(updated) = updated else {
        return load(st, "project", &pid).await;
    };
    let after = policy_body(&updated);
    let (version, hash) = (&updated["policyVersion"], &updated["policyHash"]);
    let hid = new_id("policy");
    let history = json!({"id": hid, "projectId": pid, "version": version, "hash": hash, "policy": after,
                         "changes": diff, "changedBy": p.id, "changedAt": now_ms()});
    save(st, "policy", &history).await?;
    st.audit(
        &pid,
        p,
        action,
        &pid,
        json!({"version": version, "hash": hash, "changes": diff}),
    )
    .await?;
    Ok(updated)
}

/// Role checks for policy changes: Owner or Admin for everything; allowSelfApproval (it
/// weakens separation of duties) and the domain reviewer list only by an Owner.
fn check_change_rights(role: Role, changes: &Map<String, Value>, project: &Value) -> ApiResult<()> {
    let before = policy_body(project);
    for k in ["allowSelfApproval", "domainReviewers"] {
        if changes.get(k).is_some_and(|v| before[k] != *v) && role != Role::Owner {
            return Err(Problem::denied(format!("only an Owner may change {k}")));
        }
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProjectPatch {
    /// "off" | "local" | "external" (legacy booleans: true = "local", false = "off").
    #[serde(default)]
    ai_consent: Option<Value>,
    #[serde(default)]
    allow_self_approval: Option<bool>,
}

/// Change project settings (aiConsent: Owner or Admin; allowSelfApproval: Owner only). Each
/// change is a new, audited policy version; withdrawing consent applies to the next request.
pub(crate) async fn patch_project(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let proj = project_with(&st, &p, &id, Perm::Manage).await?;
    let role = require(&proj, &p, Perm::Manage)?;
    let b: ProjectPatch = if raw.is_empty() {
        ProjectPatch {
            ai_consent: None,
            allow_self_approval: None,
        }
    } else {
        body(&raw)?
    };
    let mut changes = Map::new();
    if let Some(v) = &b.ai_consent {
        let c = AiConsent::from_value(v).ok_or_else(|| {
            Problem::invalid("aiConsent must be \"off\", \"local\" or \"external\"")
        })?;
        changes.insert("aiConsent".into(), json!(c.as_str()));
    }
    if let Some(v) = b.allow_self_approval {
        changes.insert("allowSelfApproval".into(), json!(v));
    }
    check_change_rights(role, &changes, &proj)?;
    Ok(Json(project_view(
        &change_policy(&st, &p, proj, changes, "project.policy").await?,
    )))
}

pub(crate) async fn get_policy(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let proj = project_with(&st, &p, &id, Perm::Read).await?;
    Ok(Json(policy_of(&proj)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PolicyUpdate {
    /// Optimistic concurrency: the policy version this update was based on (409 if stale).
    #[serde(default)]
    base_version: Option<u64>,
    /// "off" | "local" | "external".
    #[serde(default)]
    ai_consent: Option<Value>,
    #[serde(default)]
    allow_self_approval: Option<bool>,
    #[serde(default)]
    require_verified: Option<bool>,
    #[serde(default)]
    strict_gate: Option<bool>,
    #[serde(default)]
    require_signature: Option<bool>,
    #[serde(default)]
    /// Retention periods in days, within the limits of this server.
    retention: Option<RetentionPolicy>,
    /// Principals who review contract weakenings (Owner only; empty: every approver).
    #[serde(default)]
    domain_reviewers: Option<Vec<String>>,
}

/// Update the project policy (Owner or Admin; allowSelfApproval and domainReviewers: Owner).
/// Fields not sent keep their value. Every change is versioned, hashed and audited.
pub(crate) async fn put_policy(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let proj = project_with(&st, &p, &id, Perm::Manage).await?;
    let role = require(&proj, &p, Perm::Manage)?;
    let b: PolicyUpdate = body(&raw)?;
    let current = proj["policyVersion"].as_u64().unwrap_or(1);
    if b.base_version.is_some_and(|v| v != current) {
        return Err(Problem::conflict(format!(
            "the policy changed meanwhile (version {current}); reload and retry"
        )));
    }
    let mut changes = Map::new();
    if let Some(v) = &b.ai_consent {
        let c = AiConsent::from_value(v).ok_or_else(|| {
            Problem::invalid("aiConsent must be \"off\", \"local\" or \"external\"")
        })?;
        changes.insert("aiConsent".into(), json!(c.as_str()));
    }
    for (k, v) in [
        ("allowSelfApproval", b.allow_self_approval),
        ("requireVerified", b.require_verified),
        ("strictGate", b.strict_gate),
        ("requireSignature", b.require_signature),
    ] {
        if let Some(v) = v {
            changes.insert(k.into(), json!(v));
        }
    }
    if let Some(r) = &b.retention {
        st.cfg.retention.check(r).map_err(Problem::invalid)?;
        changes.insert("retention".into(), json!(r));
    }
    if let Some(list) = &b.domain_reviewers {
        if list.len() > 100 {
            return Err(Problem::invalid("at most 100 domain reviewers"));
        }
        let mut out: Vec<String> = vec![];
        for r in list {
            if r.is_empty() || r.len() > 200 || r.chars().any(char::is_control) {
                return Err(Problem::invalid(
                    "domain reviewers are principal ids of 1..200 characters",
                ));
            }
            if !out.contains(r) {
                out.push(r.clone());
            }
        }
        out.sort();
        changes.insert("domainReviewers".into(), json!(out));
    }
    check_change_rights(role, &changes, &proj)?;
    let proj = change_policy(&st, &p, proj, changes, "project.policy").await?;
    Ok(Json(policy_of(&proj)))
}

pub(crate) async fn list_policy_versions(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &id, Perm::Read).await?;
    page(&st, "policy", Some(&id), &q, |_| true, |v| v.clone()).await
}

// ------------------------------------------------------------------ approval requests

const ACTIONS: [&str; 3] = ["compile-unverified", "bundle-unverified", "loss-acceptance"];
const DEFAULT_TTL_S: u64 = 24 * 3600;
const MAX_TTL_S: u64 = 7 * 24 * 3600;

/// The request as served: `state` reads `expired` once a pending or approved request is past
/// its expiry (an expired request never authorizes).
fn request_view(v: &Value) -> Value {
    let mut out = v.clone();
    let open = v["state"] == "pending" || v["state"] == "approved";
    let expired = open && v["expiresAt"].as_u64().is_some_and(|e| now_ms() >= e);
    if expired {
        out["state"] = json!("expired");
    }
    out["expired"] = json!(expired);
    out
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewApprovalRequest {
    /// compile-unverified | bundle-unverified (target: a mapping version) or loss-acceptance
    /// (target: a mapping revision).
    action: String,
    target_id: String,
    #[serde(default)]
    reason: Option<String>,
    /// Lifetime in seconds (60..604800, default 86400).
    #[serde(default)]
    ttl_seconds: Option<u64>,
}

/// Ask for one explicit, expiring authorization bound to the target's digest.
pub(crate) async fn create_approval_request(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Write).await?;
    let b: NewApprovalRequest = body(&raw)?;
    if !ACTIONS.contains(&b.action.as_str()) {
        return Err(Problem::invalid(format!(
            "action must be one of {}",
            ACTIONS.join(", ")
        )));
    }
    if b.reason.as_ref().is_some_and(|r| r.len() > 2000) {
        return Err(Problem::invalid("reason must be at most 2000 characters"));
    }
    let ttl = b.ttl_seconds.unwrap_or(DEFAULT_TTL_S);
    if !(60..=MAX_TTL_S).contains(&ttl) {
        return Err(Problem::invalid(format!(
            "ttlSeconds must be 60..{MAX_TTL_S}"
        )));
    }
    let (target_kind, target, weakenings) = if b.action == "loss-acceptance" {
        let rev = load(&st, "mapping_revision", &b.target_id).await?;
        if rev["projectId"] != json!(pid) {
            return Err(Problem::not_found());
        }
        if rev["ok"] != json!(true) {
            return Err(Problem::invalid(
                "only revisions that type-check can be accepted",
            ));
        }
        let (w, _) = revision_weakenings(&st, &rev).await?;
        if w.is_empty() {
            return Err(Problem::invalid(
                "this revision weakens nothing compared with the approved version; approve it directly",
            ));
        }
        ("mapping_revision", rev, json!(w))
    } else {
        let v = load(&st, "mapping_version", &b.target_id).await?;
        if v["projectId"] != json!(pid) {
            return Err(Problem::not_found());
        }
        not_revoked(&v)?;
        ("mapping_version", v, Value::Null)
    };
    let id = new_id("apreq");
    let key = match idem_begin(
        &st,
        &p,
        &h,
        &format!("approval-request:{pid}"),
        &raw,
        "apreq",
        &id,
    )
    .await?
    {
        Idem::Replay(r) => return Ok(created(request_view(&r))),
        Idem::New(k) => k,
    };
    let now = now_ms();
    let doc = json!({
        "id": id, "projectId": pid, "action": b.action, "targetKind": target_kind, "targetId": b.target_id,
        "targetDigest": target["irDigest"], "weakenings": weakenings, "reason": b.reason,
        "requestedBy": p.id, "createdAt": now, "expiresAt": now + ttl * 1000, "state": "pending",
        "approvedBy": null, "approvedAt": null, "deniedBy": null, "deniedAt": null,
    });
    if let Err(e) = save(&st, "apreq", &doc).await {
        idem_release(&st, key).await;
        return Err(e);
    }
    st.audit(
        &pid,
        &p,
        "approval.request",
        &id,
        json!({"action": doc["action"], "targetId": doc["targetId"], "targetDigest": doc["targetDigest"]}),
    )
    .await?;
    Ok(created(request_view(&doc)))
}

pub(crate) async fn list_approval_requests(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Read).await?;
    page(&st, "apreq", Some(&pid), &q, |_| true, request_view).await
}

pub(crate) async fn get_approval_request(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (r, _) = scoped(&st, &p, "apreq", &id, Perm::Read).await?;
    Ok(Json(request_view(&r)))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Decision {
    #[serde(default)]
    note: Option<String>,
}

/// Approve a pending request (Approve permission; not its requester). A loss acceptance needs
/// a domain reviewer who is neither the requester nor the revision's author, even where
/// self-approval is allowed. Approving an approved request returns it unchanged.
pub(crate) async fn approve_approval_request(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    decide(st, h, id, raw, true).await
}

/// Deny a pending request (Approve permission). Denying a denied request returns it unchanged.
pub(crate) async fn deny_approval_request(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    decide(st, h, id, raw, false).await
}

async fn decide(
    st: St,
    h: HeaderMap,
    id: String,
    raw: Bytes,
    approve: bool,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (r, proj) = scoped(&st, &p, "apreq", &id, Perm::Approve).await?;
    let d: Decision = if raw.is_empty() {
        Decision::default()
    } else {
        body(&raw)?
    };
    let view = request_view(&r);
    let (done, other) = if approve {
        ("approved", "denied")
    } else {
        ("denied", "approved")
    };
    if view["state"] == done {
        return Ok(Json(view));
    }
    if view["state"] == "expired" {
        return Err(Problem::conflict("the approval request expired"));
    }
    if view["state"] == other {
        return Err(Problem::conflict(format!(
            "the approval request was {other} already"
        )));
    }
    if approve {
        let requester = r["requestedBy"].as_str().unwrap_or("");
        let self_ok = p.local || proj["allowSelfApproval"] == json!(true);
        if r["action"] == "loss-acceptance" {
            let rev = load(
                &st,
                "mapping_revision",
                r["targetId"].as_str().unwrap_or(""),
            )
            .await?;
            let author = rev["createdBy"].as_str().unwrap_or("");
            if !p.local && (p.id == requester || p.id == author) {
                return Err(Problem::denied(
                    "separation of duties: a loss acceptance is reviewed by someone other than its requester and the revision's author",
                ));
            }
            if !is_domain_reviewer(&proj, &p) {
                return Err(Problem::denied(
                    "only a domain reviewer of this project may accept contract weakenings",
                ));
            }
        } else if p.id == requester && !self_ok {
            return Err(Problem::denied(
                "separation of duties: the requester cannot approve their own request",
            ));
        }
    }
    let note = d.note.clone();
    let pid = p.id.clone();
    let updated = st
        .db
        .update("apreq", &id, |x| {
            if x["state"] != "pending" || x["expiresAt"].as_u64().is_some_and(|e| now_ms() >= e) {
                return false;
            }
            let (by, at) = if approve {
                ("approvedBy", "approvedAt")
            } else {
                ("deniedBy", "deniedAt")
            };
            x["state"] = json!(done);
            x[by] = json!(pid);
            x[at] = json!(now_ms());
            x["decisionNote"] = json!(note);
            true
        })
        .await
        .map_err(Problem::internal)?;
    let Some(doc) = updated else {
        // Decided or expired concurrently: report the state it is in now.
        let now = request_view(&load(&st, "apreq", &id).await?);
        return if now["state"] == done {
            Ok(Json(now))
        } else {
            Err(Problem::conflict(format!(
                "the approval request is {}",
                now["state"].as_str().unwrap_or("closed")
            )))
        };
    };
    st.audit(
        r["projectId"].as_str().unwrap_or(""),
        &p,
        if approve {
            "approval.approve"
        } else {
            "approval.deny"
        },
        &id,
        json!({"action": r["action"], "targetId": r["targetId"], "targetDigest": r["targetDigest"]}),
    )
    .await?;
    Ok(Json(request_view(&doc)))
}

/// A usable approval request: approved, not expired, of this project, for `action` on the
/// target `target_id` whose current digest is `digest`.
async fn usable_request(
    st: &St,
    project: &Value,
    id: &str,
    action: &str,
    target_id: &str,
    digest: &Value,
) -> ApiResult<Value> {
    let r = load(st, "apreq", id).await?;
    if r["projectId"] != project["id"] {
        return Err(Problem::not_found());
    }
    let view = request_view(&r);
    if r["action"] != action {
        return Err(Problem::approval(format!(
            "approval request {id} is for {}, not {action}",
            r["action"]
        )));
    }
    if r["targetId"] != json!(target_id) || r["targetDigest"] != *digest {
        return Err(Problem::approval(format!(
            "approval request {id} is bound to another target or digest"
        )));
    }
    match view["state"].as_str() {
        Some("approved") => Ok(view),
        Some("expired") => Err(Problem::approval(format!(
            "approval request {id} expired; request a new approval"
        ))),
        Some(s) => Err(Problem::approval(format!(
            "approval request {id} is {s}, not approved"
        ))),
        None => Err(Problem::internal("approval request without state")),
    }
}

/// Authorize exporting an unverified mapping version (`compile-unverified` or
/// `bundle-unverified`): refused outright under `strictGate`; otherwise by an approved request
/// bound to the version's digest, by an approver's own `allowUnverified`, or by any writer
/// when the policy does not require verification. Returns how it was authorized (audited).
pub(crate) async fn authorize_unverified(
    st: &St,
    project: &Value,
    p: &Principal,
    action: &str,
    version: &Value,
    request: Option<&str>,
) -> ApiResult<Value> {
    if strict_gate(project) {
        return Err(Problem::denied(
            "the project policy (strictGate) forbids exporting unverified mapping versions",
        ));
    }
    let policy = policy_of(project);
    if let Some(rid) = request {
        let r = usable_request(
            st,
            project,
            rid,
            action,
            version["id"].as_str().unwrap_or(""),
            &version["irDigest"],
        )
        .await?;
        return Ok(
            json!({"via": "approvalRequest", "approvalRequestId": r["id"], "approvedBy": r["approvedBy"],
                         "policyVersion": policy["version"]}),
        );
    }
    if require(project, p, Perm::Approve).is_ok() {
        return Ok(json!({"via": "approver", "by": p.id, "policyVersion": policy["version"]}));
    }
    if !require_verified(project) {
        return Ok(
            json!({"via": "policy", "requireVerified": false, "policyVersion": policy["version"]}),
        );
    }
    Err(Problem::denied(
        "exporting an unverified mapping version needs an approver, or an approved approval request",
    ))
}

/// An approved `loss-acceptance` request for exactly this revision (id and digest).
pub(crate) async fn loss_acceptance_for(
    st: &St,
    project: &Value,
    id: &str,
    rev: &Value,
) -> ApiResult<Value> {
    usable_request(
        st,
        project,
        id,
        "loss-acceptance",
        rev["id"].as_str().unwrap_or(""),
        &rev["irDigest"],
    )
    .await
}
