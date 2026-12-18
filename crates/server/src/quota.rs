//! Project quotas (CL-FR-38, §17.3 "job CPU, RAM, time, concurrency, model tokens, bytes and
//! storage budgets").
//!
//! Instance defaults come from the server configuration; an instance operator may set
//! per-project limits (`PUT /v1/projects/{id}/quota`, audited). Usage (stored bytes, model
//! calls per UTC day) lives in a `project_quota` document updated atomically, so concurrent
//! requests cannot overshoot a limit. Quotas only ever refuse work (429 `RESOURCE_LIMIT`) or
//! bound proof effort (results become UNKNOWN); they never turn a result into PROVED.
use crate::api::{body, load, who};
use crate::auth::{Perm, Principal, require, role_in};
use crate::db::now_ms;
use crate::problem::{ApiResult, Problem};
use crate::state::{AppState, St};
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuotaConfig {
    /// Jobs of one project running at once; further jobs wait in the fair queue.
    #[serde(default = "running")]
    pub max_running_jobs_per_project: usize,
    /// Bytes of schema and mapping revisions a project may store (0: unlimited).
    #[serde(default = "storage")]
    pub max_storage_bytes_per_project: u64,
    /// Model-backed suggestion calls per project and UTC day (0: none allowed).
    #[serde(default = "model_calls")]
    pub max_model_calls_per_day: u64,
    /// Largest solver memory a job profile may request; keep it at or below the worker
    /// memory limit divided by the worker threads, so the solver hits its own cap (UNKNOWN)
    /// before the container is OOM-killed (which would lose the lease).
    #[serde(default = "solver_memory")]
    pub max_solver_memory_mb: u64,
}

fn running() -> usize {
    4
}
fn storage() -> u64 {
    1024 * 1024 * 1024
}
fn model_calls() -> u64 {
    200
}
fn solver_memory() -> u64 {
    1024
}

impl Default for QuotaConfig {
    fn default() -> Self {
        serde_json::from_value(json!({})).expect("defaults")
    }
}

/// Per-project overrides an instance operator may set; absent fields use the instance default.
#[derive(Deserialize, Serialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuotaReq {
    #[serde(default)]
    pub max_queued_jobs: Option<u64>,
    #[serde(default)]
    pub max_running_jobs: Option<u64>,
    #[serde(default)]
    pub max_storage_bytes: Option<u64>,
    #[serde(default)]
    pub max_model_calls_per_day: Option<u64>,
}

/// Id of the quota document of a project (`prj_x` -> `pq_x`).
pub fn quota_id(pid: &str) -> String {
    format!("pq_{}", pid.strip_prefix("prj_").unwrap_or(pid))
}

async fn quota_doc(st: &AppState, pid: &str) -> ApiResult<Value> {
    Ok(st
        .db
        .get("project_quota", &quota_id(pid))
        .await
        .map_err(Problem::internal)?
        .unwrap_or_else(|| json!({})))
}

/// The limits in force for a project: its overrides, else the instance defaults.
pub fn effective(st: &AppState, doc: &Value) -> Value {
    let o = &doc["limits"];
    let q = &st.cfg.quotas;
    json!({
        "maxQueuedJobs": o["maxQueuedJobs"].as_u64().unwrap_or(st.cfg.max_queued_jobs_per_project as u64),
        "maxRunningJobs": o["maxRunningJobs"].as_u64().unwrap_or(q.max_running_jobs_per_project as u64),
        "maxStorageBytes": o["maxStorageBytes"].as_u64().unwrap_or(q.max_storage_bytes_per_project),
        "maxModelCallsPerDay": o["maxModelCallsPerDay"].as_u64().unwrap_or(q.max_model_calls_per_day),
    })
}

/// Queue limit (queued + running jobs) of a project.
pub async fn max_active_jobs(st: &AppState, pid: &str) -> ApiResult<usize> {
    let doc = quota_doc(st, pid).await?;
    Ok(effective(st, &doc)["maxQueuedJobs"].as_u64().unwrap_or(0) as usize)
}

/// Reserve `bytes` of the project's storage quota before storing a revision. Atomic: two
/// concurrent uploads cannot both pass the last free bytes.
pub async fn reserve_storage(st: &AppState, pid: &str, bytes: u64) -> ApiResult<()> {
    let mut refused = None;
    let st2 = st;
    st.db
        .upsert("project_quota", &quota_id(pid), pid, |d| {
            let max = effective(st2, d)["maxStorageBytes"].as_u64().unwrap_or(0);
            let used = d["usage"]["storageBytes"].as_u64().unwrap_or(0);
            if max > 0 && used.saturating_add(bytes) > max {
                refused = Some((used, max));
                return false;
            }
            d["id"] = json!(quota_id(pid));
            d["projectId"] = json!(pid);
            d["usage"]["storageBytes"] = json!(used.saturating_add(bytes));
            true
        })
        .await
        .map_err(Problem::internal)?;
    if let Some((used, max)) = refused {
        crate::metrics::quota_rejected("storage_bytes");
        return Err(Problem::limit(format!(
            "storage quota exceeded: this project stores {used} of {max} bytes and the upload needs {bytes} more"
        )));
    }
    Ok(())
}

/// Give back storage (retention or deletion removed stored revisions).
pub async fn release_storage(st: &AppState, pid: &str, bytes: u64) -> ApiResult<()> {
    st.db
        .upsert("project_quota", &quota_id(pid), pid, |d| {
            let used = d["usage"]["storageBytes"].as_u64().unwrap_or(0);
            d["id"] = json!(quota_id(pid));
            d["projectId"] = json!(pid);
            d["usage"]["storageBytes"] = json!(used.saturating_sub(bytes));
            true
        })
        .await
        .map_err(Problem::internal)?;
    Ok(())
}

fn utc_day(ms: u64) -> u64 {
    ms / 86_400_000
}

/// Count one model-provider call against the project's daily budget (refused when spent).
pub async fn charge_model_call(st: &AppState, pid: &str) -> ApiResult<()> {
    let today = utc_day(now_ms());
    let mut refused = None;
    let st2 = st;
    st.db
        .upsert("project_quota", &quota_id(pid), pid, |d| {
            let max = effective(st2, d)["maxModelCallsPerDay"]
                .as_u64()
                .unwrap_or(0);
            let used = if d["usage"]["modelCalls"]["day"].as_u64() == Some(today) {
                d["usage"]["modelCalls"]["count"].as_u64().unwrap_or(0)
            } else {
                0
            };
            if used >= max {
                refused = Some(max);
                return false;
            }
            d["id"] = json!(quota_id(pid));
            d["projectId"] = json!(pid);
            d["usage"]["modelCalls"] = json!({"day": today, "count": used + 1});
            true
        })
        .await
        .map_err(Problem::internal)?;
    if let Some(max) = refused {
        crate::metrics::quota_rejected("model_calls");
        crate::metrics::provider_call("budget");
        return Err(Problem::limit(format!(
            "model call budget exhausted: {max} calls per day for this project"
        ))
        .with_retry_after(86_400 - (now_ms() / 1000) % 86_400));
    }
    Ok(())
}

/// The effective proof-profile ceiling: the static server ceiling with memory capped at the
/// configured solver memory limit.
pub fn ceiling(st: &AppState) -> contractlens_verify::Profile {
    let mut c = crate::api::PROFILE_CEILING;
    c.memory_mb = c.memory_mb.min(st.cfg.quotas.max_solver_memory_mb);
    c
}

/// Check a client profile: within the ceiling (422), and above the default profile only for
/// members who may approve (403 for Developers and Services). A lower profile is allowed to
/// everyone: it can only make results UNKNOWN, and the gates refuse a narrowed vector bound.
pub fn check_profile(
    st: &AppState,
    proj: &Value,
    p: &Principal,
    requested: Option<contractlens_verify::Profile>,
) -> ApiResult<contractlens_verify::Profile> {
    let prof = crate::api::bounded_profile(requested)?;
    let max_mem = st.cfg.quotas.max_solver_memory_mb;
    if prof.memory_mb > max_mem {
        crate::metrics::quota_rejected("profile");
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "RESOURCE_LIMIT",
            format!(
                "profile.memoryMb must be at most {max_mem} on this server (worker memory limit)"
            ),
        ));
    }
    let d = contractlens_verify::Profile::default();
    let above = prof.max_vector_items > d.max_vector_items
        || prof.timeout_ms > d.timeout_ms
        || prof.memory_mb > d.memory_mb
        || prof.max_obligations > d.max_obligations
        || prof.total_budget_ms > d.total_budget_ms;
    if above && require(proj, p, Perm::Approve).is_err() {
        crate::metrics::quota_rejected("profile");
        return Err(Problem::denied(
            "a proof profile above the server default needs a member who may approve (Owner, Admin or Reviewer)",
        ));
    }
    Ok(prof)
}

/// The project for a quota request: members see their own quota; instance operators may
/// see and set every project's quota without becoming data readers.
async fn quota_project(st: &St, p: &Principal, pid: &str) -> ApiResult<Value> {
    let proj = load(st, "project", pid).await?;
    if p.operator || role_in(&proj, p).is_some() {
        Ok(proj)
    } else {
        Err(Problem::not_found())
    }
}

fn view(st: &AppState, pid: &str, doc: &Value) -> Value {
    let today = utc_day(now_ms());
    let calls = if doc["usage"]["modelCalls"]["day"].as_u64() == Some(today) {
        doc["usage"]["modelCalls"]["count"].as_u64().unwrap_or(0)
    } else {
        0
    };
    json!({
        "projectId": pid,
        "limits": effective(st, doc),
        "overrides": doc.get("limits").cloned().unwrap_or(json!({})),
        "usage": {"storageBytes": doc["usage"]["storageBytes"].as_u64().unwrap_or(0), "modelCallsToday": calls},
    })
}

/// `GET /v1/projects/{id}/quota`: limits in force and current usage.
pub async fn get_quota(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    quota_project(&st, &p, &id).await?;
    let doc = quota_doc(&st, &id).await?;
    Ok(Json(view(&st, &id, &doc)))
}

/// `PUT /v1/projects/{id}/quota`: an instance operator sets per-project limits (null fields
/// fall back to the instance defaults). Project roles cannot raise their own quota.
pub async fn put_quota(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    if !p.operator {
        let proj = load(&st, "project", &id).await?;
        role_in(&proj, &p).ok_or_else(Problem::not_found)?;
        return Err(Problem::denied(
            "only instance operators set project quotas",
        ));
    }
    load(&st, "project", &id).await?;
    let b: QuotaReq = body(&raw)?;
    let limits = serde_json::to_value(&b).map_err(Problem::internal)?;
    let limits: serde_json::Map<String, Value> = limits
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(_, v)| !v.is_null())
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    let doc = st
        .db
        .upsert("project_quota", &quota_id(&id), &id, |d| {
            d["id"] = json!(quota_id(&id));
            d["projectId"] = json!(id);
            d["limits"] = Value::Object(limits.clone());
            d["updatedAt"] = now_ms().into();
            d["updatedBy"] = json!(p.id);
            true
        })
        .await
        .map_err(Problem::internal)?
        .unwrap_or_default();
    st.audit(&id, &p, "project.quota", &id, json!({"limits": limits}))
        .await?;
    Ok(Json(view(&st, &id, &doc)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_ids_follow_the_project() {
        assert_eq!(quota_id("prj_0123abcd"), "pq_0123abcd");
        assert_eq!(crate::db::kind_prefix("project_quota"), "pq");
    }
}
