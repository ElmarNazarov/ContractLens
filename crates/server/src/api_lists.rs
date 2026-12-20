//! Project-wide list endpoints for the web console (drift checks, webhook deliveries, jobs).
//! Each is paged and scoped to one project; a non-member gets 404 like everywhere else.
use crate::api::{Page, page, project_with, staleness, who};
use crate::auth::Perm;
use crate::problem::{ApiResult, Problem};
use crate::state::St;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use serde::Deserialize;
use serde_json::{Value, json};

/// Drift checks of a project, oldest first (Read). The full diff is served by
/// GET /v1/drift-checks/{id}.
pub(crate) async fn list_drift_checks(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Read).await?;
    page(
        &st,
        "drift_check",
        Some(&pid),
        &q,
        |_| true,
        |d| {
            let mut v = d.clone();
            if let Some(o) = v.as_object_mut() {
                o.remove("diff");
            }
            v
        },
    )
    .await
}

/// Webhook deliveries recorded for a project (Manage: they describe repository activity).
pub(crate) async fn list_webhook_events(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Manage).await?;
    page(&st, "webhook_event", Some(&pid), &q, |_| true, Value::clone).await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct JobQuery {
    pub(crate) cursor: Option<String>,
    pub(crate) limit: Option<usize>,
    /// verification | compile | drift
    pub(crate) kind: Option<String>,
    /// queued | running | succeeded | failed | cancelled
    pub(crate) state: Option<String>,
}

const KINDS: [&str; 4] = ["verification", "compile", "drift", "bundle_replay"];
const STATES: [&str; 5] = ["queued", "running", "succeeded", "failed", "cancelled"];

/// Jobs of a project, oldest first (Read), optionally of one kind and state. Each summary
/// says whether its result is stale.
pub(crate) async fn list_project_jobs(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<JobQuery>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Read).await?;
    if let Some(k) = &q.kind
        && !KINDS.contains(&k.as_str())
    {
        return Err(Problem::invalid(format!(
            "kind must be one of {}",
            KINDS.join(", ")
        )));
    }
    if let Some(s) = &q.state
        && !STATES.contains(&s.as_str())
    {
        return Err(Problem::invalid(format!(
            "state must be one of {}",
            STATES.join(", ")
        )));
    }
    let paging = Page {
        cursor: q.cursor.clone(),
        limit: q.limit,
    };
    let (kind, state) = (q.kind.clone(), q.state.clone());
    let st2 = st.clone();
    page(
        &st,
        "job",
        Some(&pid),
        &paging,
        move |j| {
            kind.as_ref().is_none_or(|k| j["kind"] == json!(k))
                && state.as_ref().is_none_or(|s| j["state"] == json!(s))
        },
        move |j| {
            // Verification results also age with the semantics, compiler and solver; other
            // jobs are stale once marked (drift check, annotation review).
            let stale = if j["kind"] == "verification" && j["state"] == "succeeded" {
                staleness(&st2, j)
            } else if j.get("staleAt").is_some_and(|x| !x.is_null()) {
                Some(
                    j["staleReason"]
                        .as_str()
                        .unwrap_or("invalidated")
                        .to_string(),
                )
            } else {
                None
            };
            json!({"id": j["id"], "kind": j["kind"], "state": j["state"], "verdict": j["result"]["verdict"],
                   "createdAt": j["createdAt"], "createdBy": j["createdBy"],
                   "versionId": j["input"]["versionId"].as_str().map(String::from)
                       .or_else(|| j["input"]["versionIds"][0].as_str().map(String::from)),
                   "stale": stale.is_some(), "staleReason": stale})
        },
    )
    .await
}
