//! Whether compiled artifacts and bundles still stand for a current proof (CL-NFR-17,
//! CL-FR-26, §8.5 "artifacts derived from a stale proof are marked stale").
//!
//! Staleness is derived when read, from the linked verification job (`verificationJobId`):
//! an artifact is stale when that job's result is stale (drift check, annotation review, other
//! semantics, compiler or solver), when the job is gone, when the mapping version's approval
//! was revoked, or when the artifact itself was marked stale. An artifact built without a
//! verified proof (`allowUnverified`) is `unverified`, and stays so whatever the policy later
//! says. Downloads carry the same facts in `X-ContractLens-Stale` and
//! `X-ContractLens-Unverified`.
use crate::api::{Page, load, page, scoped, staleness, who};
use crate::auth::Perm;
use crate::problem::ApiResult;
use crate::state::St;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use serde_json::{Value, json};

/// The staleness of an artifact or bundle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtifactStatus {
    pub stale: bool,
    pub stale_reason: Option<String>,
    pub unverified: bool,
}

impl ArtifactStatus {
    /// Add `stale`, `staleReason` and `unverified` to a response object.
    pub fn write(&self, v: &mut Value) {
        v["stale"] = json!(self.stale);
        v["staleReason"] = json!(self.stale_reason);
        v["unverified"] = json!(self.unverified);
    }

    fn mark(&mut self, why: String) {
        if !self.stale {
            self.stale = true;
            self.stale_reason = Some(why);
        }
    }
}

fn marked(doc: &Value) -> Option<String> {
    doc.get("staleAt").is_some_and(|x| !x.is_null()).then(|| {
        doc["staleReason"]
            .as_str()
            .unwrap_or("invalidated")
            .to_string()
    })
}

/// Facts shared by compile artifacts and bundles: the version's approval and the linked
/// verification job. Returns the job when it exists.
async fn linked(
    st: &St,
    s: &mut ArtifactStatus,
    version_id: &Value,
    job_id: &Value,
) -> Option<Value> {
    if let Some(vid) = version_id.as_str()
        && let Ok(v) = load(st, "mapping_version", vid).await
        && v.get("revokedAt").is_some_and(|x| !x.is_null())
    {
        s.mark(format!("the approval of mapping version {vid} was revoked"));
    }
    let jid = job_id.as_str()?;
    match load(st, "job", jid).await {
        Ok(j) => {
            if let Some(why) = staleness(st, &j) {
                s.mark(format!("verification job {jid} is stale: {why}"));
            }
            Some(j)
        }
        Err(_) => {
            s.mark(format!("verification job {jid} no longer exists"));
            None
        }
    }
}

/// Status of the artifacts of a compile job.
pub(crate) async fn compile_status(st: &St, job: &Value) -> ArtifactStatus {
    let mut s = ArtifactStatus::default();
    if let Some(why) = marked(job) {
        s.mark(why);
    }
    let jid = &job["input"]["verificationJobId"];
    // A compile job without a linked verification compiled an unverified version.
    s.unverified = jid.is_null() || job["input"]["unverified"] == json!(true);
    linked(st, &mut s, &job["input"]["versionId"], jid).await;
    s
}

/// Status of a bundle.
pub(crate) async fn bundle_status(st: &St, bundle: &Value) -> ArtifactStatus {
    let mut s = ArtifactStatus::default();
    if let Some(why) = marked(bundle) {
        s.mark(why);
    }
    let job = linked(
        st,
        &mut s,
        &bundle["mappingVersionId"],
        &bundle["verificationJobId"],
    )
    .await;
    s.unverified = bundle["unverified"] == json!(true)
        || job.is_none_or(|j| j["result"]["verdict"] != "verified");
    s
}

/// Add the status fields to a bundle document (as served).
pub(crate) async fn artifact_status(st: &St, bundle: &mut Value) {
    bundle_status(st, bundle).await.write(bundle);
}

/// Response headers stating the status of a downloaded artifact or bundle.
pub fn stale_headers(s: &ArtifactStatus) -> [(&'static str, &'static str); 2] {
    let b = |x: bool| if x { "true" } else { "false" };
    [
        ("x-contractlens-stale", b(s.stale)),
        ("x-contractlens-unverified", b(s.unverified)),
    ]
}

/// Bundles exported from a mapping version, oldest first (Read), with their status.
pub(crate) async fn list_version_bundles(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (v, _) = scoped(&st, &p, "mapping_version", &id, Perm::Read).await?;
    let pid = v["projectId"].as_str().unwrap_or("").to_string();
    let Json(mut out) = page(
        &st,
        "bundle",
        Some(&pid),
        &q,
        |b| b["mappingVersionId"] == json!(id),
        |b| {
            let mut x = b.clone();
            if let Some(o) = x.as_object_mut() {
                o.remove("manifest");
            }
            x
        },
    )
    .await?;
    if let Some(items) = out["items"].as_array_mut() {
        for b in items {
            artifact_status(&st, b).await;
        }
    }
    Ok(Json(out))
}
