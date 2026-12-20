//! REST API /v1 (§9, §17.1).
use crate::ai::{job_repairs, suggest_mapping};
use crate::api_annotations::{
    approve_annotation_set, create_annotation_set, create_approved_ref, get_annotation_set,
    get_approved_ref, list_annotation_sets, list_approved_refs, revoke_annotation_set,
    revoke_approved_ref,
};
use crate::api_artifacts::{artifact_status, list_version_bundles, stale_headers};
use crate::api_lists::{list_drift_checks, list_project_jobs, list_webhook_events};
use crate::api_policy::{
    approve_approval_request, create_approval_request, deny_approval_request, get_approval_request,
    get_policy, list_approval_requests, list_policy_versions, patch_project, put_policy,
};
use crate::auth::{Perm, Principal, Role, require};
use crate::auth::{
    create_service_principal, list_service_principals, revoke_service_principal,
    rotate_service_principal,
};
use crate::db::{new_id, now_ms};
use crate::problem::{ApiResult, Problem};
use crate::quota::{get_quota, put_quota};
use crate::retention::{
    delete_bundle, delete_project, delete_schema, get_retention, run_maintenance, set_legal_hold,
    set_retention,
};
use crate::state::{AppState, St};
use axum::body::{Bytes, HttpBody};
use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine as _;
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::SchemaIr;
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_import::{Format, ImportOptions, detect, import};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub fn router(st: St) -> Router {
    let v1 = Router::new()
        .route("/capabilities", get(capabilities))
        .route("/toolchains", get(toolchains))
        .route("/worker-pools", get(worker_pools))
        .route("/projects", post(create_project).get(list_projects))
        .route("/projects/{id}", get(get_project).patch(patch_project))
        .route("/projects/{id}/policy", get(get_policy).put(put_policy))
        .route("/projects/{id}/policy/versions", get(list_policy_versions))
        .route(
            "/projects/{id}/approval-requests",
            post(create_approval_request).get(list_approval_requests),
        )
        .route("/approval-requests/{id}", get(get_approval_request))
        .route(
            "/approval-requests/{id}/approve",
            post(approve_approval_request),
        )
        .route("/approval-requests/{id}/deny", post(deny_approval_request))
        .route(
            "/projects/{id}/approved-refs",
            post(create_approved_ref).get(list_approved_refs),
        )
        .route("/approved-refs/{id}", get(get_approved_ref))
        .route("/approved-refs/{id}/revoke", post(revoke_approved_ref))
        .route("/projects/{id}/jobs", get(list_project_jobs))
        .route("/projects/{id}/webhook-events", get(list_webhook_events))
        .route("/projects/{id}/members", post(set_member))
        .route("/projects/{id}/audit", get(list_audit))
        .route("/projects/{id}/audit/export", get(export_audit))
        .route("/projects/{id}/quota", get(get_quota).put(put_quota))
        .route(
            "/projects/{id}/service-principals",
            post(create_service_principal).get(list_service_principals),
        )
        .route(
            "/service-principals/{id}/rotate",
            post(rotate_service_principal),
        )
        .route(
            "/service-principals/{id}/revoke",
            post(revoke_service_principal),
        )
        .route(
            "/projects/{id}/schemas",
            post(create_schema).get(list_schemas),
        )
        .route("/schemas/{id}", get(get_schema))
        .route(
            "/schemas/{id}/revisions",
            get(list_schema_revisions).post(add_schema_revision),
        )
        .route("/schemas/{id}/validate", post(validate_schema))
        .route("/schema-revisions/{id}", get(get_schema_revision))
        .route(
            "/schema-revisions/{id}/diagnostics",
            get(schema_revision_diagnostics),
        )
        .route(
            "/schema-revisions/{id}/annotation-sets",
            post(create_annotation_set).get(list_annotation_sets),
        )
        .route("/annotation-sets/{id}", get(get_annotation_set))
        .route(
            "/annotation-sets/{id}/approve",
            post(approve_annotation_set),
        )
        .route("/annotation-sets/{id}/revoke", post(revoke_annotation_set))
        .route(
            "/projects/{id}/mappings",
            post(create_mapping).get(list_mappings),
        )
        .route("/mappings/{id}", get(get_mapping))
        .route(
            "/mappings/{id}/revisions",
            get(list_mapping_revisions).post(add_mapping_revision),
        )
        .route("/mappings/{id}/validate", post(validate_mapping))
        .route("/mappings/{id}/suggestions", post(suggest_mapping))
        .route("/mappings/{id}/approve", post(approve_mapping))
        .route("/mappings/{id}/versions", get(list_versions))
        .route("/mapping-versions/{id}", get(get_version))
        .route(
            "/mapping-versions/{id}/verification-jobs",
            post(create_verification_job),
        )
        .route("/mapping-versions/{id}/obligations", get(plan_obligations))
        .route("/mapping-versions/{id}/revoke", post(revoke_version))
        .route("/mapping-versions/{id}/jobs", get(list_version_jobs))
        .route("/mapping-versions/{id}/compile", post(create_compile_job))
        .route("/mapping-versions/{id}/test", post(test_version))
        .route("/mapping-versions/{id}/bundle", post(create_bundle))
        .route("/mapping-versions/{id}/bundles", get(list_version_bundles))
        .route("/verification-jobs/{id}", get(get_job))
        .route("/verification-jobs/{id}/events", get(job_events))
        .route("/verification-jobs/{id}/obligations", get(job_obligations))
        .route("/verification-jobs/{id}/witnesses", get(job_witnesses))
        .route("/verification-jobs/{id}/repairs", post(job_repairs))
        .route("/verification-jobs/{id}/cancel", post(cancel_job))
        .route("/compilation-jobs/{id}", get(get_job))
        .route("/compilation-jobs/{id}/events", get(job_events))
        .route(
            "/compilation-jobs/{id}/diagnostics",
            get(compile_diagnostics),
        )
        .route("/compilation-jobs/{id}/artifacts", get(compile_artifacts))
        .route(
            "/compilation-jobs/{id}/artifacts/{n}",
            get(download_artifact),
        )
        .route("/compilation-jobs/{id}/cancel", post(cancel_job))
        .route(
            "/projects/{id}/compositions",
            post(create_composition).get(list_compositions),
        )
        .route("/compositions/{id}", get(get_composition))
        .route(
            "/compositions/{id}/obligations",
            get(composition_obligations),
        )
        .route(
            "/projects/{id}/drift-checks",
            post(create_drift_check).get(list_drift_checks),
        )
        .route(
            "/projects/{id}/webhooks",
            post(create_webhook_binding).get(list_webhook_bindings),
        )
        .route("/drift-checks/{id}/results", get(drift_results))
        .route("/bundles/{id}", get(get_bundle))
        .route("/bundles/{id}/manifest", get(bundle_manifest))
        .route("/bundles/{id}/download", get(bundle_download))
        .route("/bundles/{id}/verify", post(bundle_verify))
        .route("/webhooks/{provider}", post(webhook))
        // Retention, legal hold and deletion (CL-FR-37); handlers in retention.rs.
        .route("/projects/{id}", delete(delete_project))
        .route(
            "/projects/{id}/retention",
            get(get_retention).put(set_retention),
        )
        .route("/projects/{id}/legal-hold", post(set_legal_hold))
        .route("/schemas/{id}", delete(delete_schema))
        .route("/bundles/{id}", delete(delete_bundle))
        .route("/maintenance/run", post(run_maintenance))
        .route("/openapi.json", get(openapi));
    Router::new()
        .route("/health", get(|| async { Json(json!({"status": "ok"})) }))
        .route("/ready", get(crate::lifecycle::ready))
        .route("/metrics", get(crate::metrics::metrics))
        .nest("/v1", v1)
        .layer(axum::middleware::from_fn_with_state(st.clone(), guard))
        .layer(axum::middleware::from_fn_with_state(
            st.clone(),
            crate::auth::service_tokens,
        ))
        .with_state(st)
}

/// Whether an HTTP authority (`host[:port]`) names the loopback interface.
fn loopback_authority(a: &str) -> bool {
    let host = if let Some(rest) = a.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        match a.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => a,
        }
    };
    let host = host.to_ascii_lowercase();
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn is_json(ct: &str) -> bool {
    let mime = ct
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    mime == "application/json" || (mime.starts_with("application/") && mime.ends_with("+json"))
}

/// Request guard. Personal mode treats every request without a token as the local Owner, so
/// requests a browser makes on behalf of another site are refused: the Host must be a
/// loopback name (DNS rebinding) and an Origin, when sent, a loopback origin (CSRF). In every
/// mode a request body must be declared as JSON, so a cross-site "simple" request
/// (text/plain or a form) is never parsed. Webhooks keep their provider's content types.
async fn guard(State(st): State<St>, req: Request, next: Next) -> Response {
    let h = req.headers();
    if st.auth.personal {
        if let Some(host) = h.get(header::HOST)
            && !host.to_str().is_ok_and(loopback_authority)
        {
            return Problem::denied(
                "personal mode only answers requests addressed to a loopback host",
            )
            .into_response();
        }
        if let Some(origin) = h.get(header::ORIGIN) {
            let ok = origin
                .to_str()
                .ok()
                .and_then(|o| o.split_once("://"))
                .is_some_and(|(scheme, rest)| {
                    (scheme == "http" || scheme == "https") && loopback_authority(rest)
                });
            if !ok {
                return Problem::denied("cross-origin requests are refused in personal mode")
                    .into_response();
            }
        }
    }
    let empty = req.body().size_hint().exact() == Some(0)
        || h.get(header::CONTENT_LENGTH)
            .is_some_and(|v| v.as_bytes() == b"0");
    if matches!(*req.method(), Method::POST | Method::PUT | Method::PATCH)
        && !empty
        && !req.uri().path().starts_with("/v1/webhooks/")
        && !h
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(is_json)
    {
        return Problem::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "INVALID_INPUT",
            "request bodies must be sent as application/json",
        )
        .into_response();
    }
    let api = req.uri().path().starts_with("/v1/");
    let resp = next.run(req).await;
    if api { as_problem(resp) } else { resp }
}

/// Every /v1 error is a problem document (§17.1). The router and the extractors answer an
/// unknown route or method, a malformed query string or an oversized body with plain text;
/// the status and headers (`Allow`) are kept, the body is replaced.
fn as_problem(resp: Response) -> Response {
    let status = resp.status();
    if !(status.is_client_error() || status.is_server_error())
        || resp
            .headers()
            .get(header::CONTENT_TYPE)
            .is_some_and(|v| v.as_bytes().starts_with(b"application/problem+json"))
    {
        return resp;
    }
    let p = match status {
        StatusCode::NOT_FOUND => Problem::not_found(),
        StatusCode::METHOD_NOT_ALLOWED => Problem::new(
            status,
            "INVALID_INPUT",
            "this resource does not support the request method",
        ),
        StatusCode::PAYLOAD_TOO_LARGE => Problem::new(
            status,
            "RESOURCE_LIMIT",
            "the request body is larger than this server accepts",
        ),
        s if s.is_server_error() => Problem::new(s, "INTERNAL_ERROR", "internal error"),
        s => Problem::new(s, "INVALID_INPUT", "malformed request path, query or body"),
    };
    let allow = resp.headers().get(header::ALLOW).cloned();
    let mut out = p.into_response();
    if let Some(a) = allow {
        out.headers_mut().insert(header::ALLOW, a);
    }
    out
}

// ------------------------------------------------------------------ helpers

pub(crate) fn who(st: &St, h: &HeaderMap) -> ApiResult<Principal> {
    st.auth.authenticate(h)
}

pub(crate) async fn load(st: &St, kind: &str, id: &str) -> ApiResult<Value> {
    st.db
        .get(kind, id)
        .await
        .map_err(Problem::internal)?
        .ok_or_else(Problem::not_found)
}

/// Load an object and its project, enforcing `perm` (404 for non-members).
pub(crate) async fn scoped(
    st: &St,
    p: &Principal,
    kind: &str,
    id: &str,
    perm: Perm,
) -> ApiResult<(Value, Value)> {
    let o = load(st, kind, id).await?;
    let pid = o["projectId"].as_str().unwrap_or("");
    let proj = load(st, "project", pid).await?;
    require(&proj, p, perm)?;
    Ok((o, proj))
}

pub(crate) async fn project_with(st: &St, p: &Principal, id: &str, perm: Perm) -> ApiResult<Value> {
    let proj = load(st, "project", id).await?;
    require(&proj, p, perm)?;
    Ok(proj)
}

pub(crate) async fn save(st: &St, kind: &str, doc: &Value) -> ApiResult<()> {
    let id = doc["id"].as_str().unwrap_or("");
    let pid = doc["projectId"].as_str().unwrap_or(id);
    st.db
        .put(kind, id, pid, doc)
        .await
        .map_err(Problem::internal)
}

#[derive(Deserialize)]
pub struct Page {
    pub(crate) cursor: Option<String>,
    pub(crate) limit: Option<usize>,
}

fn decode_cursor(c: &Option<String>) -> ApiResult<Option<String>> {
    match c {
        None => Ok(None),
        Some(c) => {
            let b = base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(c)
                .map_err(|_| Problem::invalid("invalid cursor"))?;
            Ok(Some(
                String::from_utf8(b).map_err(|_| Problem::invalid("invalid cursor"))?,
            ))
        }
    }
}

pub(crate) async fn page(
    st: &St,
    kind: &str,
    project: Option<&str>,
    q: &Page,
    filter: impl Fn(&Value) -> bool,
    view: impl Fn(&Value) -> Value,
) -> ApiResult<Json<Value>> {
    let limit = q.limit.unwrap_or(50).clamp(1, 200);
    let mut after = decode_cursor(&q.cursor)?;
    let mut items = vec![];
    let mut more = false;
    // Scan in chunks so filters do not shorten pages.
    loop {
        let chunk = st
            .db
            .list(kind, project, after.as_deref(), limit + 1)
            .await
            .map_err(Problem::internal)?;
        let n = chunk.len();
        for v in chunk {
            after = v["id"].as_str().map(String::from);
            if filter(&v) {
                if items.len() == limit {
                    more = true;
                    break;
                }
                items.push(view(&v));
            }
        }
        if more || n <= limit {
            break;
        }
    }
    let next = if more {
        items
            .last()
            .and_then(|v| v["id"].as_str())
            .map(|id| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(id))
    } else {
        None
    };
    Ok(Json(json!({"items": items, "nextCursor": next})))
}

pub(crate) fn body<T: serde::de::DeserializeOwned>(b: &Bytes) -> ApiResult<T> {
    serde_json::from_slice(b).map_err(|e| Problem::invalid(format!("invalid request body: {e}")))
}

/// A reserved `Idempotency-Key`, released again when the creation it guards fails.
pub(crate) struct IdemKey {
    scope: String,
    reference: String,
}

pub(crate) enum Idem {
    /// Create the object (under the reserved key, if one was sent).
    New(Option<IdemKey>),
    /// The same request was already served: its object, as stored now.
    Replay(Value),
}

/// How long a reservation whose object is not stored yet counts as in flight; after that it
/// is taken to be left behind by a stopped server and a retry takes it over.
const IDEM_GRACE_MS: u64 = 60_000;

/// Idempotent creation: `Idempotency-Key` scoped by principal + route; same body returns the
/// same logical object, a different body under the same key is 409. The key is reserved for
/// `new_ref` before the object is created and released with [`idem_release`] if creating it
/// fails, so a failed request (429, validation, storage) can be retried with the same key.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn idem_begin(
    st: &St,
    p: &Principal,
    h: &HeaderMap,
    route: &str,
    raw: &Bytes,
    kind: &str,
    new_ref: &str,
) -> ApiResult<Idem> {
    let Some(key) = h.get("idempotency-key").and_then(|v| v.to_str().ok()) else {
        return Ok(Idem::New(None));
    };
    if key.is_empty() || key.len() > 200 {
        return Err(Problem::invalid(
            "Idempotency-Key must be 1..200 characters",
        ));
    }
    let scope = format!("{}|{route}|{key}", p.id);
    let hash = contractlens_core::digest::sha256(raw);
    let reserved = |scope: String| {
        Ok(Idem::New(Some(IdemKey {
            scope,
            reference: new_ref.to_string(),
        })))
    };
    match st
        .db
        .idempotency(&scope, &hash, new_ref)
        .await
        .map_err(Problem::internal)?
    {
        Ok(None) => reserved(scope),
        Ok(Some((r, age))) => match st.db.get(kind, &r).await.map_err(Problem::internal)? {
            Some(v) => Ok(Idem::Replay(v)),
            // No object yet: either the reserving request is still in flight (a concurrent
            // retry must not create a second object) or it died before storing (the server
            // stopped in between). Only a reservation older than the grace period is
            // taken over and the object created now.
            None => {
                let in_progress = |wait_ms: u64| {
                    Problem::conflict("a request with this Idempotency-Key is in progress; retry")
                        .with_retry_after(wait_ms.div_ceil(1000).clamp(1, IDEM_GRACE_MS / 1000))
                };
                if age < IDEM_GRACE_MS {
                    return Err(in_progress(IDEM_GRACE_MS - age));
                }
                if st
                    .db
                    .idempotency_replace(&scope, &r, new_ref, IDEM_GRACE_MS)
                    .await
                    .map_err(Problem::internal)?
                {
                    reserved(scope)
                } else {
                    Err(in_progress(1000))
                }
            }
        },
        Err(()) => Err(Problem::conflict(
            "Idempotency-Key reused with a different request body",
        )),
    }
}

pub(crate) async fn idem_release(st: &St, key: Option<IdemKey>) {
    if let Some(k) = key
        && let Err(e) = st.db.idempotency_release(&k.scope, &k.reference).await
    {
        tracing::warn!(error = %crate::telemetry::redact(&e), "idempotency release failed");
    }
}

pub(crate) fn created(v: Value) -> Response {
    (StatusCode::CREATED, Json(v)).into_response()
}

// ------------------------------------------------------------------ meta

async fn capabilities(State(st): State<St>, h: HeaderMap) -> ApiResult<Json<Value>> {
    who(&st, &h)?;
    Ok(Json(json!({
        "semantics": contractlens_core::SEMANTICS_VERSION,
        "irVersion": contractlens_core::IR_VERSION,
        "schemaFormats": ["jsonschema", "openapi", "graphql", "sqlddl", "odata", "csv", "schema-ir"],
        "plugins": st.plugins.values().map(|p| p.describe()).collect::<Vec<_>>(),
        "modes": ["preserve_selected", "bijective", "lens", "explicit_loss"],
        "statuses": ["PROVED", "COUNTEREXAMPLE", "UNKNOWN", "NOT_APPLICABLE", "INVALID_DOMAIN"],
        "empiricalStatuses": ["TESTED_PASS", "TESTED_FAIL"],
        "proofFragment": {
            "certified": contractlens_verify::smt::CERTIFIED_OPS,
            "runtimeOnly": contractlens_verify::smt::RUNTIME_ONLY_OPS
        },
        "compileTargets": ["wasm", "python", "typescript"],
        "defaultProfile": contractlens_verify::Profile::default(),
        "profileCeiling": crate::quota::ceiling(&st),
        "limits": {"maxBodyBytes": st.cfg.max_body_bytes, "maxQueuedJobsPerProject": st.cfg.max_queued_jobs_per_project, "quotas": st.cfg.quotas, "schema": Limits::for_schema_documents(), "mapping": Limits::for_mappings()},
        "modelProvider": if st.cfg.ai_worker_url.is_some() { "configured (per-project consent required)" } else { "off" },
    })))
}

async fn toolchains(State(st): State<St>, h: HeaderMap) -> ApiResult<Json<Value>> {
    who(&st, &h)?;
    let rt = contractlens_compile::runtime::load()
        .ok()
        .map(|b| contractlens_core::digest::sha256(&b));
    Ok(Json(json!({
        "compiler": contractlens_core::COMPILER_VERSION,
        "semantics": contractlens_core::SEMANTICS_VERSION,
        "solver": st.solver.as_ref().map(|s| &s.info),
        "wasmRuntimeDigest": rt,
        "metadataBackend": st.db.backend(),
    })))
}

async fn worker_pools(State(st): State<St>, h: HeaderMap) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    if !p.operator {
        return Err(Problem::denied("operator role required"));
    }
    let counts = st.db.job_counts().await.map_err(Problem::internal)?;
    let count = |s: &str| {
        counts
            .iter()
            .filter(|((_, state), _)| state == s)
            .map(|(_, n)| n)
            .sum::<u64>()
    };
    Ok(Json(json!({"pools": [{
        "name": "default", "role": st.cfg.role, "workers": st.cfg.workers, "workerId": st.worker_id,
        "queued": count("queued"), "running": count("running"), "succeeded": count("succeeded"), "failed": count("failed"), "cancelled": count("cancelled")
    }]})))
}

async fn openapi() -> Response {
    (
        [("content-type", "application/json")],
        include_str!("../../../schemas/openapi.json"),
    )
        .into_response()
}

// ------------------------------------------------------------------ projects

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewProject {
    name: String,
    /// Model-backed suggestions: "off" (default), "local" or "external"; legacy `true` means "local".
    #[serde(default)]
    ai_consent: Option<Value>,
    #[serde(default)]
    allow_self_approval: bool,
}

async fn create_project(State(st): State<St>, h: HeaderMap, raw: Bytes) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let b: NewProject = body(&raw)?;
    if b.name.trim().is_empty() || b.name.len() > 100 {
        return Err(Problem::invalid("name must be 1..100 characters"));
    }
    let consent = match &b.ai_consent {
        None => crate::api_policy::AiConsent::Off,
        Some(v) => crate::api_policy::AiConsent::from_value(v).ok_or_else(|| {
            Problem::invalid("aiConsent must be \"off\", \"local\" or \"external\"")
        })?,
    };
    let id = new_id("prj");
    let key = match idem_begin(&st, &p, &h, "projects", &raw, "project", &id).await? {
        Idem::Replay(proj) => {
            // The replay returns the project as it is now: only to a current member.
            require(&proj, &p, Perm::Read)?;
            return Ok(created(proj));
        }
        Idem::New(k) => k,
    };
    let mut doc = json!({"id": id, "projectId": id, "name": b.name, "createdAt": now_ms(), "createdBy": p.id, "members": {p.id.clone(): "Owner"},
                     "aiConsent": consent.as_str(), "allowSelfApproval": b.allow_self_approval});
    crate::api_policy::init_policy(&mut doc, &st.cfg.retention.defaults);
    if let Err(e) = save(&st, "project", &doc).await {
        idem_release(&st, key).await;
        return Err(e);
    }
    st.audit(&id, &p, "project.create", &id, json!({})).await?;
    Ok(created(doc))
}

async fn list_projects(
    State(st): State<St>,
    h: HeaderMap,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    page(
        &st,
        "project",
        None,
        &q,
        |v| crate::auth::role_in(v, &p).is_some(),
        crate::api_policy::project_view,
    )
    .await
}

async fn get_project(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(crate::api_policy::project_view(
        &project_with(&st, &p, &id, Perm::Read).await?,
    )))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    principal: String,
    role: Option<String>,
}

async fn set_member(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let mut proj = project_with(&st, &p, &id, Perm::Manage).await?;
    let caller = require(&proj, &p, Perm::Manage)?;
    let m: Member = body(&raw)?;
    let new = match &m.role {
        Some(r) => {
            Some(Role::parse(r).ok_or_else(|| Problem::invalid(format!("unknown role '{r}'")))?)
        }
        None => None,
    };
    let before = proj["members"].clone();
    let current = proj["members"][&m.principal].as_str().and_then(Role::parse);
    let manager = |r: Option<Role>| matches!(r, Some(Role::Owner | Role::Admin));
    if (manager(current) || manager(new)) && caller != Role::Owner {
        return Err(Problem::denied(
            "only an Owner may grant, change or revoke the Owner and Admin roles",
        ));
    }
    match (&m.role, new) {
        (Some(r), Some(_)) => proj["members"][&m.principal] = json!(r),
        _ => {
            if m.principal == p.id {
                return Err(Problem::invalid("you cannot remove yourself"));
            }
            proj["members"]
                .as_object_mut()
                .map(|o| o.remove(&m.principal));
        }
    }
    let owners = proj["members"]
        .as_object()
        .map(|o| o.values().filter(|r| *r == "Owner").count())
        .unwrap_or(0);
    if owners == 0 {
        return Err(Problem::conflict(
            "a project keeps at least one Owner; make someone else Owner first",
        ));
    }
    // Only the membership is written: a policy change or legal hold made meanwhile is kept.
    let members = proj["members"].clone();
    let proj = st
        .db
        .update("project", &id, |v| {
            if v["members"] != before {
                return false;
            }
            v["members"] = members;
            true
        })
        .await
        .map_err(Problem::internal)?
        .ok_or_else(|| Problem::conflict("the membership changed meanwhile; reload and retry"))?;
    st.audit(
        &id,
        &p,
        "project.member",
        &m.principal,
        json!({"role": m.role}),
    )
    .await?;
    Ok(Json(crate::api_policy::project_view(&proj)))
}

async fn list_audit(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &id, Perm::Manage).await?;
    page(&st, "audit", Some(&id), &q, |_| true, |v| v.clone()).await
}

/// Milliseconds encoded in a time-ordered id (`prefix_<12 hex ms><8 hex>`).
fn id_ms(id: &str) -> Option<u64> {
    let hexpart = id.split_once('_')?.1.get(..12)?;
    u64::from_str_radix(hexpart, 16).ok()
}

/// Audit events read per page by [`export_audit`].
const AUDIT_EXPORT_PAGE: usize = 500;

/// Full audit trail of a project as NDJSON, oldest first (CL-FR-37 audit export). Streamed
/// page by page, so nothing is truncated however long the trail is. Events are emitted in
/// (`at`, id) order: an event's id is minted before its `at` time, so once the scan (in id
/// order) has passed every id of a millisecond, no event with an earlier `at` can follow.
/// The export is audited when it starts and, with the number of events sent, when it ends.
async fn export_audit(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    use std::cmp::Reverse;
    use std::collections::BinaryHeap;
    let p = who(&st, &h)?;
    project_with(&st, &p, &id, Perm::Manage).await?;
    st.audit(&id, &p, "audit.export", &id, json!({"stream": true}))
        .await?;
    type Key = Reverse<(i64, String)>;
    struct S {
        st: St,
        p: Principal,
        pid: String,
        after: Option<String>,
        buf: BinaryHeap<(Key, String)>,
        sent: u64,
        done: bool,
    }
    let init = S {
        st,
        p,
        pid: id,
        after: None,
        buf: BinaryHeap::new(),
        sent: 0,
        done: false,
    };
    let stream = futures_util::stream::unfold(init, |mut s| async move {
        if s.done && s.buf.is_empty() {
            return None;
        }
        let mut horizon = u64::MAX;
        if !s.done {
            let chunk = match s
                .st
                .db
                .list("audit", Some(&s.pid), s.after.as_deref(), AUDIT_EXPORT_PAGE)
                .await
            {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("audit export {}: {e}", s.pid);
                    s.done = true;
                    s.buf.clear();
                    return Some((Err(std::io::Error::other("audit export failed")), s));
                }
            };
            s.done = chunk.len() < AUDIT_EXPORT_PAGE;
            for e in chunk {
                let eid = e["id"].as_str().unwrap_or("").to_string();
                let line = serde_json::to_string(&e).unwrap_or_default();
                s.buf
                    .push((Reverse((e["at"].as_i64().unwrap_or(0), eid.clone())), line));
                s.after = Some(eid);
            }
            if !s.done {
                horizon = s.after.as_deref().and_then(id_ms).unwrap_or(0);
            }
        }
        let mut out = String::new();
        while let Some((Reverse((at, _)), _)) = s.buf.peek() {
            if u64::try_from(*at).unwrap_or(0) >= horizon {
                break;
            }
            let (_, line) = s.buf.pop().expect("peeked");
            out.push_str(&line);
            out.push('\n');
            s.sent += 1;
        }
        if s.done && s.buf.is_empty() {
            let details = json!({"events": s.sent});
            if let Err(e) =
                s.st.audit(&s.pid, &s.p, "audit.export.complete", &s.pid, details)
                    .await
            {
                eprintln!("audit export {}: {}", s.pid, e.message);
            }
        }
        Some((Ok::<_, std::io::Error>(Bytes::from(out)), s))
    });
    Ok((
        [(axum::http::header::CONTENT_TYPE, "application/x-ndjson")],
        axum::body::Body::from_stream(stream),
    )
        .into_response())
}

// ------------------------------------------------------------------ schemas

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewSchema {
    #[serde(default)]
    name: String,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    file_name: Option<String>,
    text: String,
    /// Where the document came from (recorded only; the server never fetches it).
    #[serde(default)]
    source_uri: Option<String>,
    /// Logical namespace of the schema (set when the schema is created).
    #[serde(default)]
    namespace: Option<String>,
    /// CSV only: infer column types from sample rows when the header is untyped.
    #[serde(default)]
    csv_infer: bool,
}

/// Bounded free text recorded with a revision (no control characters).
fn valid_label(v: &str, max: usize) -> bool {
    !v.is_empty() && v.len() <= max && !v.chars().any(char::is_control)
}

/// Import a schema document on the blocking pool: imports are bounded but CPU-bound, so they
/// never stall the async workers that serve other requests.
async fn import_text(
    name: &str,
    format: Option<&str>,
    file_name: Option<&str>,
    text: &str,
    opts: &ImportOptions,
    plugins: &crate::plugins::Plugins,
) -> Result<SchemaIr, Problem> {
    if let Some(p) = format.and_then(|f| f.strip_prefix("plugin:")) {
        return crate::plugins::import(plugins, p, name, text, opts).await;
    }
    let fmt = match format {
        Some(f) => {
            Format::parse(f).ok_or_else(|| Problem::invalid(format!("unknown format '{f}'")))?
        }
        None => detect(file_name.unwrap_or(""), text)
            .ok_or_else(|| Problem::invalid("cannot detect the schema format; pass `format`"))?,
    };
    let (name, text, opts) = (name.to_string(), text.to_string(), opts.clone());
    let r = tokio::task::spawn_blocking(move || import(&name, &text, fmt, &opts))
        .await
        .map_err(Problem::internal)?;
    r.map_err(|d| {
        Problem::invalid("schema could not be imported").with_fields(
            d.iter()
                .map(|x| serde_json::to_value(x).expect("diag"))
                .collect(),
        )
    })
}

pub(crate) fn valid_name(n: &str) -> bool {
    !n.is_empty()
        && n.len() <= 64
        && n.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

async fn new_schema_revision(
    st: &St,
    p: &Principal,
    schema: &mut Value,
    b: &NewSchema,
) -> ApiResult<Value> {
    if let Some(u) = &b.source_uri
        && !valid_label(u, 2048)
    {
        return Err(Problem::invalid(
            "sourceUri must be 1..2048 characters without control characters",
        ));
    }
    let pid = schema["projectId"].as_str().unwrap_or("").to_string();
    let (opts, refs) = crate::api_annotations::import_options(st, &pid, b.csv_infer).await?;
    let ir = import_text(
        &b.name,
        b.format.as_deref(),
        b.file_name.as_deref(),
        &b.text,
        &opts,
        &st.plugins,
    )
    .await?;
    let plugin = crate::plugins::identity(&st.plugins, b.format.as_deref());
    let rev = schema["latestRevision"].as_u64().unwrap_or(0) + 1;
    let id = new_id("srev");
    let ir_bytes = serde_json::to_vec(&ir).map_or(0, |v| v.len());
    crate::quota::reserve_storage(st, &pid, (b.text.len() + ir_bytes) as u64).await?;
    // Provenance of the revision (CL-FR-02, §7 schema_revisions): where it came from, the
    // limits and importer it was parsed with, and the approved external documents it used.
    let doc = json!({
        "id": id, "projectId": pid, "schemaId": schema["id"], "revision": rev, "createdAt": now_ms(), "createdBy": p.id,
        "format": ir.format, "formatVersion": ir.format_version, "digest": ir.digest(), "sourceDigest": ir.source_digest,
        "textRef": st.cas_put(b.text.as_bytes()).await?, "sourceUri": b.source_uri, "namespace": schema["namespace"],
        "limits": opts.limits, "csvInfer": b.csv_infer,
        "importerVersion": contractlens_core::COMPILER_VERSION, "schemaIrVersion": contractlens_core::SCHEMA_IR_VERSION,
        "approvedRefs": crate::api_annotations::used_refs(&ir, &refs),
        "plugin": plugin, "ir": ir, "diagnostics": ir.diagnostics, "unsupported": ir.unsupported,
    });
    save(st, "schema_revision", &doc).await?;
    schema["latestRevision"] = rev.into();
    schema["latestRevisionId"] = json!(id);
    // The provenance of the latest revision, also on the schema itself.
    for k in ["sourceUri", "limits", "importerVersion"] {
        schema[k] = doc[k].clone();
    }
    save(st, "schema", schema).await?;
    Ok(doc)
}

async fn create_schema(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Write).await?;
    let b: NewSchema = body(&raw)?;
    if !valid_name(&b.name) {
        return Err(Problem::invalid(
            "schema name must match [A-Za-z0-9_-]{1,64}",
        ));
    }
    let existing = st
        .db
        .list("schema", Some(&pid), None, 10_000)
        .await
        .map_err(Problem::internal)?;
    if existing.iter().any(|s| s["name"] == b.name) {
        return Err(Problem::conflict(format!(
            "schema '{}' exists; POST a new revision to /v1/schemas/{{id}}/revisions",
            b.name
        )));
    }
    if let Some(ns) = &b.namespace
        && !(valid_label(ns, 128)
            && ns
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_./:".contains(c)))
    {
        return Err(Problem::invalid(
            "namespace must be 1..128 letters, digits or '-', '_', '.', '/', ':'",
        ));
    }
    let id = new_id("sch");
    let mut schema = json!({"id": id, "projectId": pid, "name": b.name, "namespace": b.namespace, "createdAt": now_ms(), "latestRevision": 0});
    let rev = new_schema_revision(&st, &p, &mut schema, &b).await?;
    st.audit(
        &pid,
        &p,
        "schema.create",
        &id,
        json!({"revision": rev["id"], "plugin": rev["plugin"]}),
    )
    .await?;
    Ok(created(json!({"schema": schema, "revision": rev})))
}

async fn list_schemas(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Read).await?;
    page(&st, "schema", Some(&pid), &q, |_| true, |v| v.clone()).await
}

async fn get_schema(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(scoped(&st, &p, "schema", &id, Perm::Read).await?.0))
}

fn rev_summary(v: &Value) -> Value {
    let mut s = v.clone();
    if let Some(o) = s.as_object_mut() {
        o.remove("ir");
    }
    s
}

async fn list_schema_revisions(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (s, _) = scoped(&st, &p, "schema", &id, Perm::Read).await?;
    let pid = s["projectId"].as_str().unwrap_or("").to_string();
    page(
        &st,
        "schema_revision",
        Some(&pid),
        &q,
        |v| v["schemaId"] == json!(id),
        rev_summary,
    )
    .await
}

async fn add_schema_revision(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (mut s, _) = scoped(&st, &p, "schema", &id, Perm::Write).await?;
    let mut b: NewSchema = body(&raw)?;
    b.name = s["name"].as_str().unwrap_or("").to_string();
    if b.namespace.is_some() && json!(b.namespace) != s["namespace"] {
        return Err(Problem::invalid(
            "the namespace is set when the schema is created and cannot change per revision",
        ));
    }
    let rev = new_schema_revision(&st, &p, &mut s, &b).await?;
    st.audit(
        s["projectId"].as_str().unwrap_or(""),
        &p,
        "schema.revision",
        &id,
        json!({"revision": rev["id"], "sourceDigest": rev["sourceDigest"], "plugin": rev["plugin"]}),
    )
    .await?;
    Ok(created(rev))
}

async fn validate_schema(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (s, _) = scoped(&st, &p, "schema", &id, Perm::Read).await?;
    let mut b: NewSchema = body(&raw)?;
    b.name = s["name"].as_str().unwrap_or("").to_string();
    let pid = s["projectId"].as_str().unwrap_or("");
    let (opts, _) = crate::api_annotations::import_options(&st, pid, b.csv_infer).await?;
    match import_text(
        &b.name,
        b.format.as_deref(),
        b.file_name.as_deref(),
        &b.text,
        &opts,
        &st.plugins,
    )
    .await
    {
        Ok(ir) => Ok(Json(
            json!({"valid": true, "digest": ir.digest(), "diagnostics": ir.diagnostics, "unsupported": ir.unsupported, "entities": ir.entities.keys().collect::<Vec<_>>()}),
        )),
        Err(e) => Ok(Json(
            json!({"valid": false, "message": e.message, "diagnostics": e.fields}),
        )),
    }
}

async fn get_schema_revision(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(
        scoped(&st, &p, "schema_revision", &id, Perm::Read).await?.0,
    ))
}

async fn schema_revision_diagnostics(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (r, _) = scoped(&st, &p, "schema_revision", &id, Perm::Read).await?;
    Ok(Json(
        json!({"diagnostics": r["diagnostics"], "unsupported": r["unsupported"]}),
    ))
}

// ------------------------------------------------------------------ mappings

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewMapping {
    #[serde(default)]
    name: Option<String>,
    text: String,
    /// Pin schema revisions by schema name (default: latest revision of each schema).
    #[serde(default)]
    schema_revisions: BTreeMap<String, String>,
    /// The suggestion this text came from: the server derives the revision's origin from it
    /// (see `api_provenance`); clients never state an origin.
    #[serde(default)]
    suggestion_id: Option<String>,
}

/// Type-check mapping text against the project's schema revisions.
pub(crate) async fn check_text(
    st: &St,
    pid: &str,
    text: &str,
    pins: &BTreeMap<String, String>,
) -> ApiResult<Value> {
    let (spec, parsed) = parse_mapping(text, &Limits::for_mappings()).map_err(|d| {
        Problem::invalid("invalid mapping").with_fields(
            d.iter()
                .map(|x| serde_json::to_value(x).expect("diag"))
                .collect(),
        )
    })?;
    let schemas = st
        .db
        .list("schema", Some(pid), None, 10_000)
        .await
        .map_err(Problem::internal)?;
    // The schema IR of a revision with its approved annotation sets applied (CL-FR-08): the
    // same reviewed semantics the CLI applies from its project file.
    let resolve = async |name: &str| -> ApiResult<(String, SchemaIr, Vec<String>)> {
        let s = schemas.iter().find(|s| s["name"] == name).ok_or_else(|| {
            Problem::invalid(format!("schema '{name}' does not exist in this project"))
        })?;
        let rid = match pins.get(name) {
            Some(r) => r.clone(),
            None => s["latestRevisionId"].as_str().unwrap_or("").to_string(),
        };
        let r = load(st, "schema_revision", &rid).await?;
        if r["schemaId"] != s["id"] {
            return Err(Problem::invalid(format!(
                "revision {rid} does not belong to schema '{name}'"
            )));
        }
        let mut ir: SchemaIr =
            serde_json::from_value(r["ir"].clone()).map_err(Problem::internal)?;
        let sets = crate::api_annotations::apply_approved(st, &r, &mut ir).await?;
        Ok((rid, ir, sets))
    };
    let (srid, src, ssets) = resolve(spec.source.schema()).await?;
    let (trid, tgt, tsets) = resolve(spec.target.schema()).await?;
    let (mut ir, mut diags) = compile(&CompileInput {
        spec: &spec,
        source: &src,
        target: &tgt,
    });
    // A plugin operation needs the exact plugin the mapping pins, installed by the operator.
    if let Some(i) = &ir {
        let adapters = contractlens_engine::adapters::adapters_of(st.plugins.values());
        let problems = contractlens_engine::adapters::preflight(i, &adapters);
        if !problems.is_empty() {
            diags.extend(problems);
            ir = None;
        }
    }
    contractlens_core::dsl::attach_spans(&parsed, &mut diags);
    Ok(json!({
        "spec": spec, "sourceSchemaRevisionId": srid, "targetSchemaRevisionId": trid,
        "annotationSets": {"source": ssets, "target": tsets},
        "ok": ir.is_some(), "irDigest": ir.as_ref().map(|i| i.digest()), "ir": ir, "diagnostics": diags,
        "sourceSchema": src, "targetSchema": tgt,
    }))
}

async fn new_mapping_revision(
    st: &St,
    p: &Principal,
    m: &mut Value,
    b: &NewMapping,
) -> ApiResult<Value> {
    let pid = m["projectId"].as_str().unwrap_or("").to_string();
    let provenance =
        crate::api_provenance::attest(st, m, b.suggestion_id.as_deref(), &b.text).await?;
    let checked = check_text(st, &pid, &b.text, &b.schema_revisions).await?;
    let rev = m["latestRevision"].as_u64().unwrap_or(0) + 1;
    let id = new_id("mrev");
    let mut doc = checked;
    doc["id"] = json!(id);
    doc["projectId"] = json!(pid);
    doc["mappingId"] = m["id"].clone();
    doc["revision"] = rev.into();
    doc["text"] = json!(b.text);
    doc["createdAt"] = now_ms().into();
    doc["createdBy"] = json!(p.id);
    for (k, v) in provenance.as_object().into_iter().flatten() {
        doc[k] = v.clone();
    }
    let bytes = serde_json::to_vec(&doc).map_or(0, |v| v.len());
    crate::quota::reserve_storage(st, &pid, bytes as u64).await?;
    save(st, "mapping_revision", &doc).await?;
    m["latestRevision"] = rev.into();
    m["latestRevisionId"] = json!(id);
    save(st, "mapping", m).await?;
    Ok(doc)
}

fn mrev_view(v: &Value) -> Value {
    let mut s = v.clone();
    if let Some(o) = s.as_object_mut() {
        for k in ["ir", "sourceSchema", "targetSchema"] {
            o.remove(k);
        }
    }
    s
}

async fn create_mapping(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Write).await?;
    let b: NewMapping = body(&raw)?;
    if b.suggestion_id.is_some() {
        return Err(Problem::invalid(
            "a suggestion belongs to an existing mapping: save it as a revision of that mapping",
        ));
    }
    let (spec, _) = parse_mapping(&b.text, &Limits::for_mappings()).map_err(|d| {
        Problem::invalid("invalid mapping").with_fields(
            d.iter()
                .map(|x| serde_json::to_value(x).expect("diag"))
                .collect(),
        )
    })?;
    let name = b
        .name
        .clone()
        .or(spec.name.clone())
        .ok_or_else(|| Problem::invalid("mapping needs a name"))?;
    if !valid_name(&name) {
        return Err(Problem::invalid(
            "mapping name must match [A-Za-z0-9_-]{1,64}",
        ));
    }
    let existing = st
        .db
        .list("mapping", Some(&pid), None, 10_000)
        .await
        .map_err(Problem::internal)?;
    if existing.iter().any(|s| s["name"] == name) {
        return Err(Problem::conflict(format!(
            "mapping '{name}' exists; POST a new revision"
        )));
    }
    let id = new_id("map");
    let mut m = json!({"id": id, "projectId": pid, "name": name, "createdAt": now_ms(), "latestRevision": 0});
    let rev = new_mapping_revision(&st, &p, &mut m, &b).await?;
    st.audit(
        &pid,
        &p,
        "mapping.create",
        &id,
        json!({"revision": rev["id"]}),
    )
    .await?;
    Ok(created(json!({"mapping": m, "revision": mrev_view(&rev)})))
}

async fn list_mappings(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Read).await?;
    page(&st, "mapping", Some(&pid), &q, |_| true, |v| v.clone()).await
}

async fn get_mapping(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(scoped(&st, &p, "mapping", &id, Perm::Read).await?.0))
}

async fn list_mapping_revisions(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (m, _) = scoped(&st, &p, "mapping", &id, Perm::Read).await?;
    let pid = m["projectId"].as_str().unwrap_or("").to_string();
    page(
        &st,
        "mapping_revision",
        Some(&pid),
        &q,
        |v| v["mappingId"] == json!(id),
        mrev_view,
    )
    .await
}

async fn add_mapping_revision(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (mut m, _) = scoped(&st, &p, "mapping", &id, Perm::Write).await?;
    let b: NewMapping = body(&raw)?;
    let rev = new_mapping_revision(&st, &p, &mut m, &b).await?;
    st.audit(
        m["projectId"].as_str().unwrap_or(""),
        &p,
        "mapping.revision",
        &id,
        json!({"revision": rev["id"], "irDigest": rev["irDigest"], "origin": rev["origin"], "suggestionId": rev["suggestionId"]}),
    )
    .await?;
    Ok(created(mrev_view(&rev)))
}

async fn validate_mapping(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (m, _) = scoped(&st, &p, "mapping", &id, Perm::Read).await?;
    let b: NewMapping = body(&raw)?;
    let c = check_text(
        &st,
        m["projectId"].as_str().unwrap_or(""),
        &b.text,
        &b.schema_revisions,
    )
    .await?;
    Ok(Json(
        json!({"ok": c["ok"], "irDigest": c["irDigest"], "diagnostics": c["diagnostics"]}),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ApproveReq {
    revision_id: String,
    #[serde(default)]
    note: Option<String>,
    /// An approved `loss-acceptance` approval request for this revision: the domain review of
    /// its contract weakenings, when the approver is not a domain reviewer.
    #[serde(default)]
    approval_request_id: Option<String>,
}

/// The latest approved, non-revoked version of a mapping (the contract a new revision is
/// compared with).
pub(crate) async fn latest_approved_version(
    st: &St,
    pid: &str,
    mapping_id: &str,
) -> ApiResult<Option<Value>> {
    let versions = st
        .db
        .list("mapping_version", Some(pid), None, 100_000)
        .await
        .map_err(Problem::internal)?;
    Ok(versions
        .into_iter()
        .filter(|v| v["mappingId"] == json!(mapping_id))
        .filter(|v| v.get("revokedAt").is_none_or(Value::is_null))
        .max_by(|a, b| {
            (a["approvedAt"].as_u64(), a["id"].as_str())
                .cmp(&(b["approvedAt"].as_u64(), b["id"].as_str()))
        }))
}

/// What a mapping revision weakens compared with the latest approved version of its mapping
/// (CL-T-26): every approved assumption when there is none.
pub(crate) async fn revision_weakenings(
    st: &St,
    rev: &Value,
) -> ApiResult<(Vec<contractlens_core::weakening::Weakening>, Option<String>)> {
    let pid = rev["projectId"].as_str().unwrap_or("");
    let spec = |text: &str| {
        parse_mapping(text, &Limits::for_mappings())
            .map(|(s, _)| s)
            .map_err(|_| Problem::internal("stored mapping text does not parse"))
    };
    let next = spec(rev["text"].as_str().unwrap_or(""))?;
    let prev = latest_approved_version(st, pid, rev["mappingId"].as_str().unwrap_or("")).await?;
    let prev_spec = match &prev {
        Some(v) => Some(spec(v["text"].as_str().unwrap_or(""))?),
        None => None,
    };
    Ok((
        contractlens_core::weakening::diff(prev_spec.as_ref(), &next),
        prev.and_then(|v| v["id"].as_str().map(String::from)),
    ))
}

async fn approve_mapping(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (m, proj) = scoped(&st, &p, "mapping", &id, Perm::Approve).await?;
    let b: ApproveReq = body(&raw)?;
    let rev = load(&st, "mapping_revision", &b.revision_id).await?;
    if rev["mappingId"] != m["id"] {
        return Err(Problem::not_found());
    }
    if rev["ok"] != json!(true) {
        return Err(Problem::invalid(
            "only revisions that type-check can be approved",
        ));
    }
    if !p.local && rev["createdBy"] == json!(p.id) && proj["allowSelfApproval"] != json!(true) {
        return Err(Problem::denied(
            "separation of duties: the author of a revision cannot approve it",
        ));
    }
    let existing = st
        .db
        .list_all("mapping_version", m["projectId"].as_str())
        .await
        .map_err(Problem::internal)?;
    if let Some(v) = existing
        .iter()
        .find(|v| v["revisionId"] == json!(b.revision_id))
    {
        return Ok(Json(v.clone()).into_response());
    }
    // A revision that weakens the contract (new equivalence, domain rule, allowed loss, ...)
    // needs a domain reviewer who is not its author, even where self-approval is allowed
    // (CL-T-26, §8.3 "no silent contract relaxation"). The reviewer may approve here, or
    // through an approved `loss-acceptance` request bound to this revision's digest.
    let (weakenings, base) = revision_weakenings(&st, &rev).await?;
    let mut review = Value::Null;
    if !weakenings.is_empty() {
        let author = rev["createdBy"].as_str().unwrap_or("");
        if p.local {
            review = json!({"by": p.id, "via": "personal-mode owner"});
        } else if p.id != author && crate::api_policy::is_domain_reviewer(&proj, &p) {
            review = json!({"by": p.id, "via": "approver"});
        } else if let Some(rid) = &b.approval_request_id {
            let req = crate::api_policy::loss_acceptance_for(&st, &proj, rid, &rev).await?;
            review = json!({"by": req["approvedBy"], "via": "approvalRequest", "approvalRequestId": req["id"]});
        } else {
            return Err(Problem::approval(format!(
                "this revision weakens the contract ({}); a domain reviewer other than its author must approve it, or approve a loss-acceptance request for it",
                weakenings
                    .iter()
                    .map(|w| format!("{} at {}", w.kind.as_str(), w.at))
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
            .with_fields(
                weakenings
                    .iter()
                    .map(|w| serde_json::to_value(w).expect("weakening"))
                    .collect(),
            ));
        }
    }
    let vid = new_id("mver");
    let doc = json!({
        "id": vid, "projectId": m["projectId"], "mappingId": id, "mappingName": m["name"], "revisionId": b.revision_id, "revision": rev["revision"],
        "irDigest": rev["irDigest"], "ir": rev["ir"], "text": rev["text"], "sourceSchema": rev["sourceSchema"], "targetSchema": rev["targetSchema"],
        "sourceSchemaRevisionId": rev["sourceSchemaRevisionId"], "targetSchemaRevisionId": rev["targetSchemaRevisionId"],
        "annotationSets": rev["annotationSets"],
        "approvedBy": p.id, "approvedAt": now_ms(), "note": b.note, "immutable": true,
        "origin": rev["origin"], "suggestionId": rev["suggestionId"], "revisionAuthor": rev["createdBy"],
        "baseVersionId": base, "weakenings": weakenings, "domainReview": review,
    });
    save(&st, "mapping_version", &doc).await?;
    // Kinds and paths only: the audit trail holds no schema values.
    let listed: Vec<Value> = weakenings
        .iter()
        .map(|w| json!({"kind": w.kind, "at": w.at}))
        .collect();
    st.audit(
        m["projectId"].as_str().unwrap_or(""),
        &p,
        "mapping.approve",
        &vid,
        json!({"revisionId": b.revision_id, "irDigest": rev["irDigest"], "weakenings": listed, "origin": rev["origin"],
               "domainReview": review, "baseVersionId": doc["baseVersionId"]}),
    )
    .await?;
    Ok(created(doc))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RevokeReq {
    reason: String,
}

/// Revoke the approval of a mapping version (CL-NFR-17): its proofs stay readable as history,
/// but no new verification, compilation or bundle can be produced from it.
async fn revoke_version(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (mut v, _) = scoped(&st, &p, "mapping_version", &id, Perm::Approve).await?;
    let b: RevokeReq = body(&raw)?;
    if b.reason.trim().is_empty() {
        return Err(Problem::invalid("a revocation needs a reason"));
    }
    if v.get("revokedAt").is_some_and(|x| !x.is_null()) {
        return Ok(Json(ver_view(&v)));
    }
    v["revokedBy"] = json!(p.id);
    v["revokedAt"] = json!(now_ms());
    v["revokeReason"] = json!(b.reason);
    save(&st, "mapping_version", &v).await?;
    st.audit(
        v["projectId"].as_str().unwrap_or(""),
        &p,
        "mapping.revoke",
        &id,
        json!({"reason": b.reason}),
    )
    .await?;
    Ok(Json(ver_view(&v)))
}

pub(crate) fn not_revoked(v: &Value) -> ApiResult<()> {
    if v.get("revokedAt").is_some_and(|x| !x.is_null()) {
        return Err(Problem::approval(
            "the approval of this mapping version was revoked; approve a new revision",
        ));
    }
    Ok(())
}

pub(crate) fn ver_view(v: &Value) -> Value {
    let mut s = v.clone();
    if let Some(o) = s.as_object_mut() {
        for k in ["ir", "sourceSchema", "targetSchema"] {
            o.remove(k);
        }
    }
    s
}

async fn list_versions(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (m, _) = scoped(&st, &p, "mapping", &id, Perm::Read).await?;
    let pid = m["projectId"].as_str().unwrap_or("").to_string();
    page(
        &st,
        "mapping_version",
        Some(&pid),
        &q,
        |v| v["mappingId"] == json!(id),
        ver_view,
    )
    .await
}

async fn get_version(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(ver_view(
        &scoped(&st, &p, "mapping_version", &id, Perm::Read).await?.0,
    )))
}

// ------------------------------------------------------------------ jobs

async fn plan_obligations(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (v, _) = scoped(&st, &p, "mapping_version", &id, Perm::Read).await?;
    let ir = version_ir(&v)?;
    let profile = contractlens_verify::Profile::default();
    Ok(Json(
        json!({"mappingVersionId": id, "mode": ir.mode, "irDigest": v["irDigest"], "obligations": contractlens_verify::plan(std::slice::from_ref(&ir)),
                   "assumptions": ir.assumptions, "defaultProfile": profile}),
    ))
}

async fn list_version_jobs(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (v, _) = scoped(&st, &p, "mapping_version", &id, Perm::Read).await?;
    let pid = v["projectId"].as_str().unwrap_or("").to_string();
    page(&st, "job", Some(&pid), &q, |j| j["input"]["versionIds"] == json!([id]) || j["input"]["versionId"] == json!(id), |j| {
        let (stale, why, gate) = job_view(&st, j);
        json!({"id": j["id"], "kind": j["kind"], "state": j["state"], "verdict": j["result"]["verdict"], "createdAt": j["createdAt"],
               "stale": stale, "staleReason": why, "gate": gate})
    }).await
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct VerifyReq {
    #[serde(default)]
    profile: Option<contractlens_verify::Profile>,
    #[serde(default)]
    samples: Option<usize>,
}

#[allow(clippy::too_many_arguments)]
async fn enqueue(
    st: &St,
    p: &Principal,
    h: &HeaderMap,
    raw: &Bytes,
    route: &str,
    pid: &str,
    kind: &str,
    input: Value,
) -> ApiResult<Response> {
    let id = new_id("job");
    let key = match idem_begin(st, p, h, route, raw, "job", &id).await? {
        Idem::Replay(j) => return Ok((StatusCode::ACCEPTED, Json(j)).into_response()),
        Idem::New(k) => k,
    };
    match create_job(st, p, &id, pid, kind, input).await {
        Ok(doc) => Ok((StatusCode::ACCEPTED, Json(doc)).into_response()),
        Err(e) => {
            idem_release(st, key).await;
            Err(e)
        }
    }
}

/// Queue a job, enforcing the per-project queue limit.
async fn create_job(
    st: &St,
    p: &Principal,
    id: &str,
    pid: &str,
    kind: &str,
    input: Value,
) -> ApiResult<Value> {
    // The policy the job was admitted under (§7 policies/version/hash).
    let policy = crate::api_policy::policy_of(&load(st, "project", pid).await?);
    let doc = json!({"id": id, "projectId": pid, "kind": kind, "state": "queued", "input": input, "createdBy": p.id, "createdAt": now_ms(),
                     "attempts": 0, "cancelRequested": false, "result": null, "error": null,
                     "policyVersion": policy["version"], "policyHash": policy["hash"],
                     "traceparent": crate::telemetry::current_traceparent()});
    // Admission is atomic (concurrent requests cannot exceed the project's queue limit), and
    // the job, its `queued` event and the outbox entry are stored in the same transaction.
    let max = crate::quota::max_active_jobs(st, pid).await?;
    if !st
        .db
        .insert_job_if_below(&doc, max, vec![json!({"type": "queued", "at": now_ms()})])
        .await
        .map_err(Problem::internal)?
    {
        crate::metrics::quota_rejected("queued_jobs");
        return Err(Problem::limit("too many queued jobs for this project"));
    }
    st.audit(pid, p, "job.create", id, json!({"kind": kind}))
        .await?;
    Ok(doc)
}

/// Server ceilings for client-chosen proof profiles (CL-NFR-03): a client may spend less
/// effort than the default, never unbounded effort.
pub const PROFILE_CEILING: contractlens_verify::Profile = contractlens_verify::Profile {
    max_vector_items: 64,
    timeout_ms: 10 * 60 * 1000,
    memory_mb: 8 * 1024,
    max_obligations: 1_000,
    total_budget_ms: 2 * 60 * 60 * 1000,
};

pub(crate) fn bounded_profile(
    p: Option<contractlens_verify::Profile>,
) -> ApiResult<contractlens_verify::Profile> {
    let p = p.unwrap_or_default();
    let c = &PROFILE_CEILING;
    for (name, v, max) in [
        (
            "maxVectorItems",
            u64::from(p.max_vector_items),
            u64::from(c.max_vector_items),
        ),
        ("timeoutMs", p.timeout_ms, c.timeout_ms),
        ("memoryMb", p.memory_mb, c.memory_mb),
        (
            "maxObligations",
            p.max_obligations as u64,
            c.max_obligations as u64,
        ),
        ("totalBudgetMs", p.total_budget_ms, c.total_budget_ms),
    ] {
        if v > max {
            return Err(Problem::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "RESOURCE_LIMIT",
                format!("profile.{name} must be at most {max} on this server"),
            ));
        }
    }
    Ok(p)
}

async fn create_verification_job(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (v, proj) = scoped(&st, &p, "mapping_version", &id, Perm::Write).await?;
    not_revoked(&v)?;
    let b: VerifyReq = if raw.is_empty() {
        VerifyReq::default()
    } else {
        body(&raw)?
    };
    let profile = crate::quota::check_profile(&st, &proj, &p, b.profile)?;
    let input = json!({"versionIds": [id], "profile": profile, "samples": b.samples.unwrap_or(2000).min(20_000)});
    enqueue(
        &st,
        &p,
        &h,
        &raw,
        &format!("verify:{id}"),
        v["projectId"].as_str().unwrap_or(""),
        "verification",
        input,
    )
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CompileReq {
    #[serde(default = "all_targets")]
    targets: Vec<String>,
    #[serde(default)]
    allow_unverified: bool,
    /// An approved `compile-unverified` approval request for this mapping version.
    #[serde(default)]
    approval_request_id: Option<String>,
}

fn all_targets() -> Vec<String> {
    vec!["wasm".into(), "python".into(), "typescript".into()]
}

/// Why a verification result no longer stands for its inputs: invalidated by a drift check,
/// or proved by a different verifier semantics, compiler or solver than this server runs.
pub(crate) fn staleness(st: &AppState, job: &Value) -> Option<String> {
    if job.get("staleAt").is_some_and(|x| !x.is_null()) {
        return Some(
            job["staleReason"]
                .as_str()
                .unwrap_or("invalidated")
                .to_string(),
        );
    }
    // The same version checks as the CLI gate (§9 "CLI and CI same semantics").
    let r = &job["result"]["report"];
    let text = |v: &Value| {
        v.as_str()
            .map(str::to_string)
            .unwrap_or_else(|| v.to_string())
    };
    let recorded = r["solver"]
        .is_object()
        .then(|| (text(&r["solver"]["name"]), text(&r["solver"]["version"])));
    contractlens_engine::staleness_of(
        &text(&r["semantics"]),
        &text(&r["compiler"]),
        recorded.as_ref().map(|(n, v)| (n.as_str(), v.as_str())),
        st.solver.as_ref().map(|s| &s.info),
    )
}

/// Read-only staleness and gate view of a job for clients (CL-FR-31, CL-FR-33): `stale`,
/// `staleReason` and `gate {eligible, reason}`, computed on every read and never written back;
/// the verdict is never rewritten. Only a succeeded verification job (or one a drift check
/// marked) can be stale; `gate` says whether it may gate compilation and bundle export.
pub(crate) fn job_view(st: &AppState, job: &Value) -> (bool, Option<String>, Value) {
    let marked = job.get("staleAt").is_some_and(|x| !x.is_null());
    let proved = job["kind"] == "verification"
        && job["state"] == "succeeded"
        && job["result"]["report"].is_object();
    let why = if marked || proved {
        staleness(st, job)
    } else {
        None
    };
    let gate = match proof_gate(st, job) {
        Ok(()) => json!({"eligible": true, "reason": null}),
        Err(_) if job["kind"] != "verification" => json!({"eligible": false,
            "reason": "only a verification job can gate compilation and bundle export"}),
        Err(r) => json!({"eligible": false, "reason": r}),
    };
    (why.is_some(), why, gate)
}

/// A job document with the read-only fields of [`job_view`].
fn with_job_view(st: &AppState, mut job: Value) -> Value {
    let (stale, why, gate) = job_view(st, &job);
    job["stale"] = json!(stale);
    job["staleReason"] = json!(why);
    job["gate"] = gate;
    job
}

/// Whether a verification job may gate compilation and bundle export: it succeeded with
/// verdict `verified`, is not stale, and was proved over at least the default vector bound
/// (a smaller `maxVectorItems` narrows the proved domain; the other bounds can only turn
/// results into UNKNOWN, never into PROVED).
pub(crate) fn proof_gate(st: &AppState, job: &Value) -> Result<(), String> {
    if job["kind"] != "verification" || job["state"] != "succeeded" {
        return Err("the verification job has not succeeded".into());
    }
    if job["result"]["verdict"] != "verified" {
        return Err(format!("its verdict is {}", job["result"]["verdict"]));
    }
    if let Some(why) = staleness(st, job) {
        return Err(format!("the result is stale: {why}"));
    }
    let used = job["result"]["report"]["profile"]["maxVectorItems"]
        .as_u64()
        .or_else(|| job["input"]["profile"]["maxVectorItems"].as_u64())
        .unwrap_or(0);
    let default = u64::from(contractlens_verify::Profile::default().max_vector_items);
    if used < default {
        return Err(format!(
            "it was proved with maxVectorItems {used}, below the default {default}"
        ));
    }
    Ok(())
}

async fn verified_job_for(st: &St, pid: &str, vid: &str) -> ApiResult<Option<Value>> {
    let jobs = st
        .db
        .list_all("job", Some(pid))
        .await
        .map_err(Problem::internal)?;
    Ok(jobs
        .into_iter()
        .rev()
        .find(|j| j["input"]["versionIds"] == json!([vid]) && proof_gate(st, j).is_ok()))
}

async fn create_compile_job(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (v, proj) = scoped(&st, &p, "mapping_version", &id, Perm::Write).await?;
    not_revoked(&v)?;
    let b: CompileReq = if raw.is_empty() {
        serde_json::from_value(json!({})).expect("default")
    } else {
        body(&raw)?
    };
    for t in &b.targets {
        if !["wasm", "python", "typescript"].contains(&t.as_str()) {
            return Err(Problem::invalid(format!("unknown target '{t}'")));
        }
    }
    let pid = v["projectId"].as_str().unwrap_or("").to_string();
    let verified = verified_job_for(&st, &pid, &id).await?;
    if verified.is_none() {
        if !b.allow_unverified {
            return Err(Problem::approval(
                "compile requires a current succeeded verification job with verdict `verified` over the default profile (or allowUnverified by an approver)",
            ));
        }
        let how = crate::api_policy::authorize_unverified(
            &st,
            &proj,
            &p,
            "compile-unverified",
            &v,
            b.approval_request_id.as_deref(),
        )
        .await?;
        st.audit(&pid, &p, "compile.unverified", &id, how).await?;
    }
    let input = json!({"versionId": id, "targets": b.targets, "unverified": verified.is_none(),
                       "verificationJobId": verified.map(|j| j["id"].clone())});
    enqueue(
        &st,
        &p,
        &h,
        &raw,
        &format!("compile:{id}"),
        &pid,
        "compile",
        input,
    )
    .await
}

async fn job_scoped(st: &St, h: &HeaderMap, id: &str, perm: Perm) -> ApiResult<Value> {
    let p = who(st, h)?;
    Ok(scoped(st, &p, "job", id, perm).await?.0)
}

async fn get_job(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let j = job_scoped(&st, &h, &id, Perm::Read).await?;
    Ok(Json(with_job_view(&st, j)))
}

#[derive(Deserialize)]
struct EvQuery {
    after: Option<u64>,
}

/// How often an open event stream re-checks that its caller may still read the job (§17.1:
/// authorization is checked on SSE too, not only when the stream opens).
const SSE_REAUTH_MS: u64 = 2_000;

/// Server-sent events with ids; reconnect with `Last-Event-ID` (or `?after=`). The caller's
/// access is re-checked every [`SSE_REAUTH_MS`]; the stream ends with an `end` event as soon
/// as it is revoked (membership removed or role changed).
async fn job_events(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<EvQuery>,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    scoped(&st, &p, "job", &id, Perm::Read).await?;
    let start = h
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse().ok())
        .or(q.after)
        .unwrap_or(0u64);
    const TERMINAL: [&str; 3] = ["succeeded", "failed", "cancelled"];
    let is_terminal = |e: &Value| TERMINAL.contains(&e["type"].as_str().unwrap_or(""));
    let end = |why: &str| {
        futures_util::stream::iter(vec![Ok::<Event, std::convert::Infallible>(
            Event::default()
                .event("end")
                .data(json!({"reason": why}).to_string()),
        )])
    };
    let authorized_at = std::time::Instant::now();
    let stream = futures_util::stream::unfold(
        (st, id, start, false, false, p, authorized_at),
        move |(st, id, after, done, mut seen, p, mut authorized_at)| async move {
            if done {
                return None;
            }
            let mut waited = 0u64;
            let mut grace = 0u64;
            loop {
                if authorized_at.elapsed().as_millis() as u64 >= SSE_REAUTH_MS {
                    if scoped(&st, &p, "job", &id, Perm::Read).await.is_err() {
                        return Some((
                            end("access revoked"),
                            (st, id, after, true, seen, p, authorized_at),
                        ));
                    }
                    authorized_at = std::time::Instant::now();
                }
                let evs = st.db.events(&id, after).await.unwrap_or_default();
                if !evs.is_empty() {
                    let seen = seen || evs.iter().any(is_terminal);
                    let last = evs.last().and_then(|e| e["seq"].as_u64()).unwrap_or(after);
                    let batch: Vec<Result<Event, std::convert::Infallible>> = evs
                        .iter()
                        .map(|e| {
                            Ok(Event::default()
                                .id(e["seq"].to_string())
                                .event(e["type"].as_str().unwrap_or("message"))
                                .data(e.to_string()))
                        })
                        .collect();
                    return Some((
                        futures_util::stream::iter(batch),
                        (st, id, last, false, seen, p, authorized_at),
                    ));
                }
                let job = st.db.get("job", &id).await.ok().flatten();
                let terminal = job
                    .as_ref()
                    .is_some_and(|j| TERMINAL.contains(&j["state"].as_str().unwrap_or("")));
                // The worker appends the terminal event right after it stores the terminal
                // state: end the stream only once that event was delivered (here or in an
                // earlier connection), or after a grace period for jobs that have none.
                if terminal && !seen {
                    seen = st
                        .db
                        .events(&id, 0)
                        .await
                        .unwrap_or_default()
                        .iter()
                        .take(after as usize)
                        .any(is_terminal);
                }
                if (terminal && (seen || grace >= 3_000)) || waited > 600_000 {
                    return Some((
                        futures_util::stream::iter(vec![Ok(Event::default()
                            .event("end")
                            .data("{}"))]),
                        (st, id, after, true, seen, p, authorized_at),
                    ));
                }
                // A draining server ends open streams so shutdown is not held up; clients
                // reconnect (with Last-Event-ID) to another replica.
                if st.lifecycle.draining() {
                    return Some((
                        end("shutdown"),
                        (st, id, after, true, seen, p, authorized_at),
                    ));
                }
                if terminal {
                    grace += 300;
                }
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                waited += 300;
            }
        },
    );
    use futures_util::StreamExt;
    Ok(Sse::new(stream.flatten())
        .keep_alive(KeepAlive::default())
        .into_response())
}

async fn job_obligations(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let j = job_scoped(&st, &h, &id, Perm::Read).await?;
    let r = &j["result"]["report"];
    let (stale, why, gate) = job_view(&st, &j);
    Ok(Json(
        json!({"jobId": j["id"], "kind": j["kind"], "state": j["state"], "verdict": j["result"]["verdict"], "summary": r["summary"], "assumptions": r["assumptions"], "solver": r["solver"],
                   "stale": stale, "staleReason": why, "gate": gate,
                   "semantics": r["semantics"], "compiler": r["compiler"], "irDigests": r.get("irDigests").cloned().unwrap_or(json!([])),
                   "versionIds": j["input"]["versionIds"].as_array().cloned().unwrap_or_else(|| j["input"]["versionId"].as_str().map(|v| vec![json!(v)]).unwrap_or_default()),
                   "narrowedScope": r.get("narrowedScope").cloned().unwrap_or(json!([])),
                   "profile": r["profile"], "obligations": r["results"].as_array().map(|a| a.iter().map(|o| {
                       let mut o = o.clone();
                       if let Some(m) = o.as_object_mut() { m.remove("smt"); m.remove("witness"); }
                       o
                   }).collect::<Vec<_>>())}),
    ))
}

async fn job_witnesses(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let j = job_scoped(&st, &h, &id, Perm::Read).await?;
    let mut out = vec![];
    for o in j["result"]["report"]["results"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        if o["witness"]["validated"] == json!(true) && o["status"] == "COUNTEREXAMPLE" {
            out.push(json!({"obligation": o["id"], "source": "solver", "witness": o["witness"]}));
        }
        if !o["empirical"]["witness"].is_null() {
            out.push(json!({"obligation": o["id"], "source": "empirical", "witness": o["empirical"]["witness"]}));
        }
    }
    Ok(Json(json!({"items": out})))
}

async fn cancel_job(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (_, proj) = scoped(&st, &p, "job", &id, Perm::Operate).await?;
    // Atomic against the worker: a job that finished meanwhile stays finished. The state
    // change and its events are stored in one transaction.
    let by = p.id.clone();
    let updated = st
        .db
        .update_with_events(
            "job",
            &id,
            |j| match j["state"].as_str().unwrap_or("") {
                "queued" => {
                    j["state"] = json!("cancelled");
                    j["finishedAt"] = now_ms().into();
                    true
                }
                "running" if j["cancelRequested"] != json!(true) => {
                    j["cancelRequested"] = json!(true);
                    true
                }
                _ => false, // idempotent on terminal and already cancelled jobs
            },
            |j| {
                let mut evs = vec![json!({"type": "cancel_requested", "at": now_ms(), "by": by})];
                if j["state"] == "cancelled" {
                    evs.push(json!({"type": "cancelled", "at": now_ms()}));
                }
                evs
            },
        )
        .await
        .map_err(Problem::internal)?;
    let j = match updated {
        Some((j, _)) => {
            if let Some(flag) = st.cancels.lock().await.get(&id) {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            st.audit(
                j["projectId"].as_str().unwrap_or(""),
                &p,
                "job.cancel",
                &id,
                json!({}),
            )
            .await?;
            j
        }
        None => load(&st, "job", &id).await?,
    };
    if require(&proj, &p, Perm::Read).is_ok() {
        return Ok(Json(j));
    }
    // Operators run jobs without reading project data: state only, never input or results.
    Ok(Json(json!({
        "id": j["id"], "projectId": j["projectId"], "kind": j["kind"], "state": j["state"],
        "cancelRequested": j["cancelRequested"], "attempts": j["attempts"],
        "createdAt": j["createdAt"], "startedAt": j["startedAt"], "finishedAt": j["finishedAt"],
    })))
}

async fn compile_diagnostics(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let j = job_scoped(&st, &h, &id, Perm::Read).await?;
    Ok(Json(
        json!({"state": j["state"], "error": j["error"], "diagnostics": j["result"]["diagnostics"]}),
    ))
}

async fn compile_artifacts(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let j = job_scoped(&st, &h, &id, Perm::Read).await?;
    // Whether the artifacts still stand for a current proof (CL-NFR-17, §8.5).
    let mut v = json!({"state": j["state"], "artifacts": j["result"]["artifacts"],
                       "verificationJobId": j["input"]["verificationJobId"]});
    let status = crate::api_artifacts::compile_status(&st, &j).await;
    status.write(&mut v);
    Ok(Json(v))
}

async fn download_artifact(
    State(st): State<St>,
    h: HeaderMap,
    Path((id, n)): Path<(String, usize)>,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (j, _) = scoped(&st, &p, "job", &id, Perm::Read).await?;
    let a = j["result"]["artifacts"]
        .get(n)
        .ok_or_else(Problem::not_found)?;
    let bytes = st.cas_get(a["sha256"].as_str().unwrap_or("")).await?;
    let status = crate::api_artifacts::compile_status(&st, &j).await;
    st.audit(
        j["projectId"].as_str().unwrap_or(""),
        &p,
        "artifact.download",
        &id,
        json!({"index": n, "sha256": a["sha256"], "target": a["target"], "stale": status.stale}),
    )
    .await?;
    let name = a["path"]
        .as_str()
        .unwrap_or("artifact")
        .rsplit('/')
        .next()
        .unwrap_or("artifact")
        .replace('"', "");
    Ok((
        stale_headers(&status),
        [
            ("content-type", "application/octet-stream".to_string()),
            (
                "content-disposition",
                format!("attachment; filename=\"{name}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TestReq {
    #[serde(default)]
    fixtures: Vec<contractlens_engine::Fixture>,
    #[serde(default)]
    samples: Option<usize>,
}

pub(crate) fn version_ir(v: &Value) -> ApiResult<TransformIr> {
    let ir: TransformIr = serde_json::from_value(v["ir"].clone()).map_err(Problem::internal)?;
    if json!(ir.digest()) != v["irDigest"] {
        return Err(Problem::internal("stored IR does not match its digest"));
    }
    Ok(ir)
}

async fn test_version(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (v, _) = scoped(&st, &p, "mapping_version", &id, Perm::Write).await?;
    not_revoked(&v)?;
    let b: TestReq = body(&raw)?;
    let ir = version_ir(&v)?;
    let samples = b.samples.unwrap_or(300).min(2000);
    let adapters = contractlens_engine::adapters::adapters_of(st.plugins.values());
    let r = tokio::task::spawn_blocking(move || {
        let _plugins = contractlens_engine::adapters::serve(adapters, None);
        contractlens_engine::run_tests(&ir, &b.fixtures, samples, &[])
    })
    .await
    .map_err(Problem::internal)??;
    Ok(Json(serde_json::to_value(r).expect("json")))
}

// ------------------------------------------------------------------ compositions & drift

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewComposition {
    name: String,
    stages: Vec<String>,
}

async fn create_composition(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Write).await?;
    let b: NewComposition = body(&raw)?;
    if b.stages.len() < 2 || b.stages.len() > 8 {
        return Err(Problem::invalid("a composition has 2..8 stages"));
    }
    let mut warnings = vec![];
    let mut prev: Option<Value> = None;
    for s in &b.stages {
        let v = load(&st, "mapping_version", s).await?;
        if v["projectId"] != json!(pid) {
            return Err(Problem::not_found());
        }
        not_revoked(&v)?;
        if let Some(pv) = &prev
            && pv["targetSchemaRevisionId"] != v["sourceSchemaRevisionId"]
        {
            warnings.push(format!(
                "{} -> {}: hand-off schema revisions differ; checked as an obligation",
                pv["id"], v["id"]
            ));
        }
        prev = Some(v);
    }
    let id = new_id("cmp");
    // The key guards the composition itself; a replay returns it with its job.
    let key = match idem_begin(
        &st,
        &p,
        &h,
        &format!("compose:{pid}"),
        &raw,
        "composition",
        &id,
    )
    .await?
    {
        Idem::Replay(c) => {
            let job = load(&st, "job", c["verificationJobId"].as_str().unwrap_or("")).await?;
            return Ok(created(json!({"composition": c, "job": job})));
        }
        Idem::New(k) => k,
    };
    let made = async {
        let input = json!({"versionIds": b.stages, "profile": contractlens_verify::Profile::default(), "samples": 2000, "compositionId": id});
        let jobv = create_job(&st, &p, &new_id("job"), &pid, "verification", input).await?;
        let doc = json!({"id": id, "projectId": pid, "name": b.name, "stages": b.stages, "warnings": warnings, "verificationJobId": jobv["id"], "createdAt": now_ms(), "createdBy": p.id});
        save(&st, "composition", &doc).await?;
        Ok(created(json!({"composition": doc, "job": jobv})))
    }
    .await;
    if made.is_err() {
        idem_release(&st, key).await;
    }
    made
}

async fn list_compositions(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Read).await?;
    page(&st, "composition", Some(&pid), &q, |_| true, |v| v.clone()).await
}

async fn get_composition(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(
        scoped(&st, &p, "composition", &id, Perm::Read).await?.0,
    ))
}

async fn composition_obligations(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (c, _) = scoped(&st, &p, "composition", &id, Perm::Read).await?;
    job_obligations(
        State(st),
        h,
        Path(c["verificationJobId"].as_str().unwrap_or("").to_string()),
    )
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DriftReq {
    from_revision_id: String,
    to_revision_id: String,
}

async fn create_drift_check(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Write).await?;
    let b: DriftReq = body(&raw)?;
    let doc = run_drift_check(&st, &p.id, &pid, &b.from_revision_id, &b.to_revision_id).await?;
    st.audit(
        &pid,
        &p,
        "drift.check",
        doc["id"].as_str().unwrap_or(""),
        json!({"fromRevisionId": b.from_revision_id, "toRevisionId": b.to_revision_id,
               "affectedMappingVersions": doc["affectedMappingVersions"].as_array().map_or(0, Vec::len)}),
    )
    .await?;
    Ok(created(doc))
}

/// Check that two schema revisions are revisions of one schema of project `pid`.
async fn drift_revisions(st: &St, pid: &str, from: &str, to: &str) -> ApiResult<(Value, Value)> {
    let a = load(st, "schema_revision", from).await?;
    let c = load(st, "schema_revision", to).await?;
    if a["projectId"] != json!(pid)
        || c["projectId"] != json!(pid)
        || a["schemaId"] != c["schemaId"]
    {
        return Err(Problem::invalid(
            "both revisions must belong to the same schema of this project",
        ));
    }
    Ok((a, c))
}

/// Mark the results derived from mapping version `vid` stale: its verification and compile
/// jobs (of `jobs`, the project's jobs) and its bundles. Results already stale keep their
/// first reason. `cause` names the document that invalidated them (e.g. the drift check).
/// Returns the ids of the jobs and bundles marked now.
pub(crate) async fn mark_version_stale(
    st: &St,
    pid: &str,
    vid: &str,
    jobs: &[Value],
    reason: &str,
    cause: (&str, &str),
) -> ApiResult<(Vec<Value>, Vec<Value>)> {
    let mark = |d: &mut Value| {
        if d.get("staleAt").is_some_and(|x| !x.is_null()) {
            return false;
        }
        d["staleAt"] = now_ms().into();
        d["staleReason"] = json!(reason);
        d[cause.0] = json!(cause.1);
        true
    };
    let mut stale = vec![];
    for j in jobs.iter().filter(|j| {
        j["input"]["versionId"] == json!(vid)
            || j["input"]["versionIds"]
                .as_array()
                .is_some_and(|a| a.contains(&json!(vid)))
    }) {
        let jid = j["id"].as_str().unwrap_or("");
        if st
            .db
            .update("job", jid, mark)
            .await
            .map_err(Problem::internal)?
            .is_some()
        {
            stale.push(json!(jid));
        }
    }
    let mut bundles = vec![];
    for bd in st
        .db
        .list("bundle", Some(pid), None, 100_000)
        .await
        .map_err(Problem::internal)?
        .iter()
        .filter(|bd| bd["mappingVersionId"] == json!(vid))
    {
        let bid = bd["id"].as_str().unwrap_or("");
        if st
            .db
            .update("bundle", bid, mark)
            .await
            .map_err(Problem::internal)?
            .is_some()
        {
            bundles.push(json!(bid));
        }
    }
    crate::metrics::stale_results(stale.len());
    Ok((stale, bundles))
}

/// Compare two revisions of a schema of project `pid`, mark the proofs of affected mapping
/// versions stale and store the drift check (also run by the worker for `drift` jobs).
pub(crate) async fn run_drift_check(
    st: &St,
    by: &str,
    pid: &str,
    from: &str,
    to: &str,
) -> ApiResult<Value> {
    let b = DriftReq {
        from_revision_id: from.to_string(),
        to_revision_id: to.to_string(),
    };
    let (a, c) = drift_revisions(st, pid, from, to).await?;
    let old: SchemaIr = serde_json::from_value(a["ir"].clone()).map_err(Problem::internal)?;
    let new: SchemaIr = serde_json::from_value(c["ir"].clone()).map_err(Problem::internal)?;
    // The diff is computed once, on the blocking pool, and reused for every mapping version.
    let overall = {
        let o = old.clone();
        tokio::task::spawn_blocking(move || contractlens_engine::drift_check(&o, &new, None))
            .await
            .map_err(Problem::internal)?
    };
    let id = new_id("drf");
    // Every job and version of the project, read page by page: a capped list would skip
    // the newest ones and leave their proofs open to the gates (fail-open).
    let jobs = st
        .db
        .list_all("job", Some(pid))
        .await
        .map_err(Problem::internal)?;
    let mut affected = vec![];
    for v in st
        .db
        .list_all("mapping_version", Some(pid))
        .await
        .map_err(Problem::internal)?
    {
        if v["sourceSchemaRevisionId"] != json!(b.from_revision_id)
            && v["targetSchemaRevisionId"] != json!(b.from_revision_id)
        {
            continue;
        }
        let ir = version_ir(&v)?;
        let r = contractlens_engine::drift_impact(&old, &overall.diff, Some(&ir));
        if !r.affected.is_empty() {
            let status = if r.exit == contractlens_engine::exit::VIOLATION {
                "breaking"
            } else {
                "reverify"
            };
            // Invalidate the linked results (CL-NFR-17): the compile and bundle gates refuse
            // stale verification jobs until the version is verified again.
            let reason = format!(
                "drift check {id}: schema revision {} -> {} is {status} for this mapping version",
                b.from_revision_id, b.to_revision_id
            );
            let (stale, stale_bundles) = mark_version_stale(
                st,
                pid,
                v["id"].as_str().unwrap_or(""),
                &jobs,
                &reason,
                ("staleDriftCheckId", &id),
            )
            .await?;
            affected.push(json!({"mappingVersionId": v["id"], "mapping": v["mappingName"], "changes": r.affected,
                                 "impactedObligations": r.impacted,
                                 "status": status, "staleProof": true, "staleJobs": stale, "staleBundles": stale_bundles}));
        }
    }
    let doc = json!({"id": id, "projectId": pid, "fromRevisionId": b.from_revision_id, "toRevisionId": b.to_revision_id, "diff": overall.diff,
                     "affectedMappingVersions": affected, "createdAt": now_ms(), "createdBy": by});
    save(st, "drift_check", &doc).await?;
    Ok(doc)
}

async fn drift_results(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(
        scoped(&st, &p, "drift_check", &id, Perm::Read).await?.0,
    ))
}

// ------------------------------------------------------------------ bundles

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BundleReq {
    #[serde(default)]
    verification_job_id: Option<String>,
    #[serde(default)]
    allow_unverified: bool,
    /// An approved `bundle-unverified` approval request for this mapping version.
    #[serde(default)]
    approval_request_id: Option<String>,
}

async fn create_bundle(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (v, proj) = scoped(&st, &p, "mapping_version", &id, Perm::Write).await?;
    not_revoked(&v)?;
    let b: BundleReq = if raw.is_empty() {
        BundleReq::default()
    } else {
        body(&raw)?
    };
    let pid = v["projectId"].as_str().unwrap_or("").to_string();
    let job = match &b.verification_job_id {
        Some(j) => {
            let j = load(&st, "job", j).await?;
            if j["projectId"] != json!(pid)
                || j["input"]["versionIds"] != json!([id])
                || j["state"] != "succeeded"
            {
                return Err(Problem::invalid(
                    "the verification job must be a succeeded job of this mapping version",
                ));
            }
            j
        }
        None => verified_job_for(&st, &pid, &id).await?.ok_or_else(|| {
            Problem::approval("no verified verification job for this mapping version")
        })?,
    };
    // A stale result is never exported, not even by an approver: it no longer describes the
    // contract. Verify the mapping version again.
    if let Some(why) = staleness(&st, &job) {
        return Err(Problem::approval(format!(
            "the verification result is stale ({why}); verify the mapping version again"
        )));
    }
    let mut unverified = Value::Null;
    if let Err(why) = proof_gate(&st, &job) {
        if !b.allow_unverified {
            return Err(Problem::approval(format!(
                "bundle export requires a verification with verdict `verified` over the default profile (or allowUnverified by an approver): {why}"
            )));
        }
        unverified = crate::api_policy::authorize_unverified(
            &st,
            &proj,
            &p,
            "bundle-unverified",
            &v,
            b.approval_request_id.as_deref(),
        )
        .await?;
    }
    if crate::api_policy::require_signature(&proj) && st.signing_key.is_none() {
        return Err(Problem::denied(
            "the project policy requires signed bundles, and this server has no signing key",
        ));
    }
    let policy = crate::api_policy::policy_of(&proj);
    let ir = version_ir(&v)?;
    let report: contractlens_verify::Report =
        serde_json::from_value(job["result"]["report"].clone()).map_err(Problem::internal)?;
    let stored = contractlens_engine::store::Stored {
        meta: contractlens_engine::store::ResultMeta {
            id: job["id"].as_str().unwrap_or("").to_string(),
            kind: "verification".into(),
            name: v["mappingName"].as_str().unwrap_or("mapping").to_string(),
            created_at: now_ms() / 1000,
            mapping_paths: vec![],
            mapping_digests: vec![contractlens_core::digest::sha256(
                v["text"].as_str().unwrap_or("").as_bytes(),
            )],
            ir_digests: vec![ir.digest()],
            source_schema_digests: vec![],
            target_schema_digests: vec![],
            verdict: report.verdict.clone(),
        },
        report,
        irs: vec![ir],
        specs: vec![v["text"].as_str().unwrap_or("").to_string()],
        schemas: vec![(
            serde_json::from_value(v["sourceSchema"].clone()).map_err(Problem::internal)?,
            serde_json::from_value(v["targetSchema"].clone()).map_err(Problem::internal)?,
        )],
    };
    let key = st.signing_key.clone();
    let solver = st.solver.clone();
    let zip = tokio::task::spawn_blocking(move || {
        contractlens_engine::export_bundle(&stored, key.as_ref(), solver.as_ref())
    })
    .await
    .map_err(Problem::internal)??;
    let verified =
        contractlens_compile::bundle::verify(&zip, &[], false).map_err(Problem::internal)?;
    let bid = new_id("bdl");
    let digest = st.cas_put(&zip).await?;
    let doc = json!({"id": bid, "projectId": pid, "mappingVersionId": id, "verificationJobId": job["id"], "sha256": digest, "size": zip.len(),
                     "signed": st.signing_key.is_some(), "manifest": verified.manifest, "createdAt": now_ms(), "createdBy": p.id,
                     "unverified": !unverified.is_null(), "unverifiedAuthorization": unverified,
                     "policyVersion": policy["version"], "policyHash": policy["hash"]});
    save(&st, "bundle", &doc).await?;
    st.audit(
        &pid,
        &p,
        "bundle.export",
        &bid,
        json!({"sha256": digest, "unverified": doc["unverified"]}),
    )
    .await?;
    let mut view = doc;
    artifact_status(&st, &mut view).await;
    Ok(created(view))
}

async fn get_bundle(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (mut b, _) = scoped(&st, &p, "bundle", &id, Perm::Read).await?;
    if let Some(o) = b.as_object_mut() {
        o.remove("manifest");
    }
    artifact_status(&st, &mut b).await;
    Ok(Json(b))
}

async fn bundle_manifest(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (b, _) = scoped(&st, &p, "bundle", &id, Perm::Read).await?;
    // The body is the bundle's own (signed) manifest, unchanged; whether it still stands is
    // reported in headers (and in GET /bundles/{id}).
    let status = crate::api_artifacts::bundle_status(&st, &b).await;
    Ok((stale_headers(&status), Json(b["manifest"].clone())).into_response())
}

async fn bundle_download(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (b, _) = scoped(&st, &p, "bundle", &id, Perm::Read).await?;
    let bytes = st.cas_get(b["sha256"].as_str().unwrap_or("")).await?;
    let status = crate::api_artifacts::bundle_status(&st, &b).await;
    st.audit(
        b["projectId"].as_str().unwrap_or(""),
        &p,
        "bundle.download",
        &id,
        json!({"sha256": b["sha256"], "stale": status.stale}),
    )
    .await?;
    Ok((
        stale_headers(&status),
        [
            ("content-type", "application/zip".to_string()),
            (
                "content-disposition",
                format!("attachment; filename=\"{id}.clbundle.zip\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BundleVerifyReq {
    #[serde(default)]
    trusted_keys: Vec<String>,
    #[serde(default)]
    replay: bool,
}

/// How long `POST /bundles/{id}/verify` with `replay` waits for its worker job before
/// answering 202 with the job id.
const REPLAY_WAIT_MS: u64 = 120_000;

async fn bundle_verify(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (b, proj) = scoped(&st, &p, "bundle", &id, Perm::Read).await?;
    let req: BundleVerifyReq = if raw.is_empty() {
        BundleVerifyReq::default()
    } else {
        body(&raw)?
    };
    // Retention expired the bundle: nothing is left to verify or replay.
    if b["sha256"].as_str().is_none() {
        return Err(Problem::not_found());
    }
    let mut keys = vec![];
    for k in &req.trusted_keys {
        keys.push(
            contractlens_compile::bundle::verifying_key_from_hex(k).map_err(Problem::invalid)?,
        );
    }
    if let Some(k) = &st.signing_key {
        keys.push(k.verifying_key());
    }
    let require_sig = b["signed"] == json!(true) || crate::api_policy::require_signature(&proj);
    if req.replay {
        // Replay runs the solver: it is a worker job (queue quota and fair scheduling apply),
        // never work in the API process. The request waits for it within a bound.
        let pid = b["projectId"].as_str().unwrap_or("").to_string();
        let jid = new_id("job");
        let input = json!({"bundleId": id, "trustedKeys": req.trusted_keys});
        create_job(&st, &p, &jid, &pid, "bundle_replay", input).await?;
        let deadline = now_ms() + REPLAY_WAIT_MS;
        loop {
            let j = load(&st, "job", &jid).await?;
            match j["state"].as_str().unwrap_or("") {
                "succeeded" => {
                    let mut r = j["result"].clone();
                    r["jobId"] = json!(jid);
                    return Ok(Json(r).into_response());
                }
                "failed" | "cancelled" => {
                    return Ok(Json(json!({"valid": false, "jobId": jid, "message": j["error"]["message"].as_str().unwrap_or("replay did not complete")})).into_response());
                }
                _ if now_ms() >= deadline => {
                    return Ok((StatusCode::ACCEPTED, Json(json!({"valid": false, "pending": true, "jobId": jid,
                        "message": "the replay is still running: follow /v1/verification-jobs/{jobId}"}))).into_response());
                }
                _ => tokio::time::sleep(std::time::Duration::from_millis(200)).await,
            }
        }
    }
    let zip = st.cas_get(b["sha256"].as_str().unwrap_or("")).await?;
    Ok(Json(
        match contractlens_compile::bundle::verify(&zip, &keys, require_sig) {
            Ok(v) => {
                json!({"valid": true, "signedBy": v.signed_by, "files": v.manifest.files.len()})
            }
            Err(e) => json!({"valid": false, "message": e}),
        },
    )
    .into_response())
}

// ------------------------------------------------------------------ webhooks

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewWebhookBinding {
    /// Provider path segment the deliveries arrive on (`/v1/webhooks/{provider}`), e.g. github.
    provider: String,
    /// Repository routed to this project: GitHub `repository.full_name` or GitLab `project.path_with_namespace`.
    repository: String,
    /// Name of the secret file in the server's webhook secrets directory (`webhookSecretsDir`).
    secret_ref: String,
    /// How deliveries authenticate: "hmac" (default; a signature over the body) or
    /// "gitlab-token" (GitLab's static `X-Gitlab-Token`, provider gitlab only; weaker: the
    /// token is not bound to the body or a time).
    #[serde(default)]
    auth: Option<String>,
}

/// The authentication mode of a webhook binding ("hmac" unless it opted in to a token).
fn binding_auth(b: &Value) -> &str {
    b["auth"].as_str().unwrap_or("hmac")
}

/// Constant-time comparison of two secrets (the length is not hidden).
fn secret_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn valid_repository(r: &str) -> bool {
    r.len() <= 200
        && r.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./".contains(c))
        && r.split('/').all(|s| !s.is_empty() && s != "." && s != "..")
}

fn same_repository(binding: &Value, provider: &str, repository: &str) -> bool {
    binding["provider"] == json!(provider)
        && binding["repository"]
            .as_str()
            .is_some_and(|r| r.eq_ignore_ascii_case(repository))
}

/// A non-empty secret file (trimmed); read per request so a rotation needs no restart.
fn secret_file(path: &std::path::Path) -> Option<Vec<u8>> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.as_bytes().to_vec())
}

/// The secret a binding's `secretRef` names: a non-empty file in the project's own
/// subdirectory `webhookSecretsDir/<projectId>/`, so a project can only reference secrets
/// provisioned for it.
fn binding_secret(st: &St, pid: &str, secret_ref: &str) -> Option<Vec<u8>> {
    binding_secrets(st, pid, secret_ref).into_iter().next()
}

/// The binding's current secret and, during a rotation, `<secretRef>.previous` (same
/// directory): deliveries signed with either are accepted until the previous file is removed.
fn binding_secrets(st: &St, pid: &str, secret_ref: &str) -> Vec<Vec<u8>> {
    let Some(dir) = st.cfg.webhook_secrets_dir.as_ref() else {
        return vec![];
    };
    if !valid_name(pid) || !valid_name(secret_ref) {
        return vec![];
    }
    let base = std::path::Path::new(dir).join(pid);
    let Some(current) = secret_file(&base.join(secret_ref)) else {
        return vec![];
    };
    let mut keys = vec![current];
    keys.extend(secret_file(&base.join(format!("{secret_ref}.previous"))));
    keys
}

/// The instance webhook secret (`webhookSecretFile`, re-read per request; the value read at
/// startup if the file is briefly missing) and, during a rotation, `<file>.previous`.
fn instance_webhook_secrets(st: &St) -> Vec<Vec<u8>> {
    let Some(f) = st.cfg.webhook_secret_file.as_deref() else {
        return vec![];
    };
    let mut keys = vec![];
    keys.extend(secret_file(std::path::Path::new(f)).or_else(|| st.webhook_secret.clone()));
    keys.extend(secret_file(std::path::Path::new(&format!("{f}.previous"))));
    keys
}

/// Bind a repository's webhook deliveries to this project (CL-FR-36): deliveries from that
/// repository must be signed with the referenced secret and are recorded in this project.
async fn create_webhook_binding(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Manage).await?;
    let b: NewWebhookBinding = body(&raw)?;
    if !valid_name(&b.provider) {
        return Err(Problem::invalid(
            "provider must be 1..64 letters, digits, '-' or '_'",
        ));
    }
    if !valid_repository(&b.repository) {
        return Err(Problem::invalid(
            "repository must be a path such as owner/name (letters, digits, '-', '_', '.')",
        ));
    }
    let auth = b.auth.as_deref().unwrap_or("hmac");
    match auth {
        "hmac" => {}
        "gitlab-token" if b.provider == "gitlab" => {}
        "gitlab-token" => {
            return Err(Problem::invalid(
                "auth gitlab-token is only available for provider gitlab",
            ));
        }
        _ => {
            return Err(Problem::invalid(
                "auth must be \"hmac\" or \"gitlab-token\"",
            ));
        }
    }
    if st.cfg.webhook_secrets_dir.is_none() {
        return Err(Problem::invalid(
            "the server has no webhook secrets directory (webhookSecretsDir)",
        ));
    }
    if binding_secret(&st, &pid, &b.secret_ref).is_none() {
        return Err(Problem::invalid(
            "secretRef must name a non-empty secret file in this project's directory of the webhook secrets directory",
        ));
    }
    let existing = st
        .db
        .list("webhook_binding", Some(&pid), None, 100_000)
        .await
        .map_err(Problem::internal)?;
    if existing
        .iter()
        .any(|x| same_repository(x, &b.provider, &b.repository))
    {
        return Err(Problem::conflict(
            "this repository is already bound to the project",
        ));
    }
    let id = new_id("whb");
    let doc = json!({"id": id, "projectId": pid, "provider": b.provider, "repository": b.repository,
                     "secretRef": b.secret_ref, "auth": auth, "createdAt": now_ms(), "createdBy": p.id});
    save(&st, "webhook_binding", &doc).await?;
    st.audit(
        &pid,
        &p,
        "webhook.bind",
        &id,
        json!({"provider": b.provider, "repository": b.repository, "auth": auth}),
    )
    .await?;
    Ok(created(doc))
}

async fn list_webhook_bindings(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Manage).await?;
    page(
        &st,
        "webhook_binding",
        Some(&pid),
        &q,
        |_| true,
        |v| v.clone(),
    )
    .await
}

/// Queue a drift check in the binding's project for a delivery's `schemaChange`
/// (`fromRevisionId`, `toRevisionId`: revisions of one schema of that project).
async fn enqueue_webhook_drift(
    st: &St,
    binding: &Value,
    event: &str,
    change: &Value,
) -> ApiResult<String> {
    let pid = binding["projectId"].as_str().unwrap_or("");
    let (Some(from), Some(to)) = (
        change["fromRevisionId"].as_str(),
        change["toRevisionId"].as_str(),
    ) else {
        return Err(Problem::invalid(
            "schemaChange needs fromRevisionId and toRevisionId",
        ));
    };
    drift_revisions(st, pid, from, to).await?;
    let by = Principal {
        id: format!("webhook:{}", binding["id"].as_str().unwrap_or("")),
        local: false,
        operator: false,
    };
    let jid = new_id("job");
    let input = json!({"fromRevisionId": from, "toRevisionId": to, "webhookEventId": event, "bindingId": binding["id"]});
    create_job(st, &by, &jid, pid, "drift", input).await?;
    st.audit(pid, &by, "webhook.drift", &jid, json!({"event": event}))
        .await?;
    Ok(jid)
}

/// Signed webhook receiver. A delivery is routed by provider and repository (GitHub
/// `repository.full_name`, GitLab `project.path_with_namespace`) to the projects that bound
/// that repository and must be signed with a bound secret; it is recorded in each of those
/// projects, and a `schemaChange` in the body queues a drift check there. Deliveries of
/// unbound repositories are accepted only with the instance secret (`webhookSecretFile`)
/// and recorded outside any project.
/// `X-ContractLens-Signature: sha256=<hex HMAC of "<timestamp>.<body>">`,
/// `X-ContractLens-Timestamp` within 5 minutes and a unique `X-ContractLens-Delivery`;
/// GitHub-style `X-Hub-Signature-256` + `X-GitHub-Delivery` are accepted too. Each signed
/// message is accepted once whatever its delivery id; GitHub-style signatures carry no
/// timestamp, so their replay protection rests on that record alone.
/// GitLab's native `X-Gitlab-Token` is accepted only for bindings that opted in to
/// `auth: gitlab-token` (see [`gitlab_token_delivery`]).
async fn webhook(
    State(st): State<St>,
    h: HeaderMap,
    Path(provider): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    use hmac::{KeyInit, Mac};
    if !valid_name(&provider) {
        return Err(Problem::not_found());
    }
    // Cheap checks first: no database or secret-file access for unsigned or stale requests.
    let hv = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(String::from);
    let reject = |reason: &str, msg: &str| {
        crate::metrics::webhook_rejected(reason);
        Problem::denied(msg)
    };
    let (sig, signed, delivery) = if let Some(s) = hv("x-contractlens-signature") {
        let ts: i64 = hv("x-contractlens-timestamp")
            .and_then(|t| t.parse().ok())
            .ok_or_else(|| reject("format", "missing timestamp"))?;
        let now = (now_ms() / 1000) as i64;
        if (now - ts).abs() > 300 {
            return Err(reject("stale", "stale webhook timestamp"));
        }
        let mut m = ts.to_string().into_bytes();
        m.push(b'.');
        m.extend_from_slice(&raw);
        (s, m, hv("x-contractlens-delivery"))
    } else if let Some(s) = hv("x-hub-signature-256") {
        (s, raw.to_vec(), hv("x-github-delivery"))
    } else if let Some(token) = hv("x-gitlab-token") {
        return gitlab_token_delivery(&st, &h, &provider, &raw, &token).await;
    } else {
        return Err(reject("format", "missing signature"));
    };
    let hexsig = sig
        .strip_prefix("sha256=")
        .ok_or_else(|| reject("format", "bad signature format"))?;
    let want = hex::decode(hexsig).map_err(|_| reject("format", "bad signature format"))?;
    let payload: Value = serde_json::from_slice(&raw).unwrap_or(Value::Null);
    let repository = payload["repository"]["full_name"]
        .as_str()
        .or(payload["project"]["path_with_namespace"].as_str());
    let bindings = st
        .db
        .list("webhook_binding", None, None, 1_000_000)
        .await
        .map_err(Problem::internal)?;
    if bindings.is_empty() && st.webhook_secret.is_none() {
        crate::metrics::webhook_rejected("unbound");
        return Err(Problem::not_found());
    }
    // The keys that may sign this delivery: the bindings of its repository, and the
    // instance secret (recorded instance-wide; a binding cannot switch that off).
    let mut keys: Vec<(Option<&Value>, Vec<u8>)> = vec![];
    for b in &bindings {
        // Token bindings never accept a signature made with their (static) token.
        if binding_auth(b) == "hmac" && repository.is_some_and(|r| same_repository(b, &provider, r))
        {
            let pid = b["projectId"].as_str().unwrap_or("");
            let secrets = binding_secrets(&st, pid, b["secretRef"].as_str().unwrap_or(""));
            if secrets.is_empty() {
                tracing::warn!(binding = %b["id"].as_str().unwrap_or(""), "webhook binding secret unavailable");
            }
            keys.extend(secrets.into_iter().map(|k| (Some(b), k)));
        }
    }
    keys.extend(instance_webhook_secrets(&st).into_iter().map(|k| (None, k)));
    let mut hits: Vec<Option<&Value>> = vec![];
    for (b, k) in keys {
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(&k).map_err(Problem::internal)?;
        mac.update(&signed);
        // Current and previous secret of one binding count once.
        if mac.verify_slice(&want).is_ok()
            && !hits
                .iter()
                .any(|h| h.map(|v| &v["id"]) == b.map(|v| &v["id"]))
        {
            hits.push(b);
        }
    }
    if hits.is_empty() {
        return Err(reject("signature", "invalid signature"));
    }
    let delivery = delivery.ok_or_else(|| reject("format", "missing delivery id"))?;
    // The delivery id is chosen by the sender and not signed, so a captured request could be
    // replayed under a fresh id (or another provider path). The signature is bound to the
    // body (and, natively, the timestamp): each signed message is accepted once.
    if !st
        .db
        .record_delivery(&format!("sig:{}", hex::encode(&want)))
        .await
        .map_err(Problem::internal)?
    {
        crate::metrics::webhook_rejected("replay");
        return Err(Problem::conflict("duplicate delivery (replay)"));
    }
    if !st
        .db
        .record_delivery(&format!("{provider}:{delivery}"))
        .await
        .map_err(Problem::internal)?
    {
        crate::metrics::webhook_rejected("replay");
        return Err(Problem::conflict("duplicate delivery (replay)"));
    }
    let event = hv("x-github-event").or(hv("x-contractlens-event"));
    record_webhook(
        &st, &provider, &delivery, event, "hmac", &raw, &payload, repository, hits,
    )
    .await
}

/// A GitLab delivery authenticated by `X-Gitlab-Token` (CL-FR-36). GitLab sends a static
/// shared secret, not a signature: it is compared in constant time with the secret of each
/// `gitlab-token` binding of the repository (`project.path_with_namespace`). The token is not
/// bound to the body or a time, so replay protection rests on recording each
/// `X-Gitlab-Event-UUID` and each body digest once; deploy it behind TLS only (see
/// SECURITY.md). HMAC bindings and the instance secret are never satisfied by a token.
async fn gitlab_token_delivery(
    st: &St,
    h: &HeaderMap,
    provider: &str,
    raw: &Bytes,
    token: &str,
) -> ApiResult<Response> {
    let hv = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(String::from);
    let payload: Value = serde_json::from_slice(raw).unwrap_or(Value::Null);
    let repository = payload["project"]["path_with_namespace"].as_str();
    let bindings = st
        .db
        .list("webhook_binding", None, None, 1_000_000)
        .await
        .map_err(Problem::internal)?;
    let mut hits = vec![];
    for b in &bindings {
        if binding_auth(b) != "gitlab-token"
            || !repository.is_some_and(|r| same_repository(b, provider, r))
        {
            continue;
        }
        let pid = b["projectId"].as_str().unwrap_or("");
        match binding_secret(st, pid, b["secretRef"].as_str().unwrap_or("")) {
            Some(k) if secret_eq(&k, token.trim().as_bytes()) => hits.push(Some(b)),
            Some(_) => {}
            None => eprintln!("webhook binding {}: secret unavailable", b["id"]),
        }
    }
    if hits.is_empty() {
        return Err(Problem::denied("invalid token"));
    }
    let delivery =
        hv("x-gitlab-event-uuid").ok_or_else(|| Problem::denied("missing delivery id"))?;
    if !st
        .db
        .record_delivery(&format!(
            "gitlab-body:{}",
            contractlens_core::digest::sha256(raw)
        ))
        .await
        .map_err(Problem::internal)?
        || !st
            .db
            .record_delivery(&format!("{provider}:{delivery}"))
            .await
            .map_err(Problem::internal)?
    {
        return Err(Problem::conflict("duplicate delivery (replay)"));
    }
    record_webhook(
        st,
        provider,
        &delivery,
        hv("x-gitlab-event"),
        "gitlab-token",
        raw,
        &payload,
        repository,
        hits,
    )
    .await
}

/// Record an authenticated delivery in each project whose binding accepted it (or
/// instance-wide for the instance secret) and queue the drift checks of a `schemaChange`.
#[allow(clippy::too_many_arguments)]
async fn record_webhook(
    st: &St,
    provider: &str,
    delivery: &str,
    event_name: Option<String>,
    auth: &str,
    raw: &Bytes,
    payload: &Value,
    repository: Option<&str>,
    hits: Vec<Option<&Value>>,
) -> ApiResult<Response> {
    let (mut ids, mut drift_jobs) = (vec![], vec![]);
    for b in hits {
        let id = new_id("whk");
        let pid = b
            .and_then(|b| b["projectId"].as_str())
            .unwrap_or("_webhooks");
        let mut event = json!({"id": id, "projectId": pid, "bindingId": b.map(|b| &b["id"]), "provider": provider,
                               "delivery": delivery, "receivedAt": now_ms(), "auth": auth,
                               "event": event_name, "bytes": raw.len(),
                               "repository": repository, "ref": payload["ref"]});
        if let Some(b) = b
            && let Some(change) = payload.get("schemaChange")
        {
            // The delivery is recorded already: a drift check that cannot be queued is noted
            // on the event instead of failing (and so burning) the delivery.
            match enqueue_webhook_drift(st, b, &id, change).await {
                Ok(jid) => {
                    event["driftJobId"] = json!(jid);
                    drift_jobs.push(jid);
                }
                Err(e) => event["driftCheckError"] = json!(e.message),
            }
        }
        save(st, "webhook_event", &event).await?;
        ids.push(id);
    }
    Ok((
        StatusCode::ACCEPTED,
        Json(json!({"accepted": true, "id": ids[0], "events": ids, "driftJobs": drift_jobs})),
    )
        .into_response())
}
