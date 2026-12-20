//! Schema annotation sets and approved external references over REST (CL-FR-08, CL-FR-02,
//! CL-FR-31).
//!
//! An annotation set holds reviewed semantics (units, identity, PII, meaning, ...) for fields
//! of one schema revision, bound to that revision's source digest. Annotations are never
//! inferred and never approved automatically: a member submits a set, an approver other than
//! its author approves it, and only approved, non-revoked sets are applied when a mapping is
//! type-checked. Approving or revoking a set marks the proofs and bundles of the mapping
//! versions built on that revision stale.
//!
//! Approved references are the project's allowlist of external documents a schema may
//! `$ref`: a URI, the sha256 of its text and the text itself (kept in the content store).
//! The server never fetches anything; a reference that is not on the list stays denied.
use crate::api::{
    Idem, Page, body, created, idem_begin, idem_release, load, mark_version_stale, page,
    project_with, save, scoped, who,
};
use crate::auth::{Perm, Principal};
use crate::db::{new_id, now_ms};
use crate::problem::{ApiResult, Problem};
use crate::state::St;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::Response;
use contractlens_core::diag::Diagnostic;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{AnnotationSet, Annotations, SchemaIr};
use contractlens_import::ImportOptions;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Most annotated fields in one set.
const MAX_FIELDS: usize = 10_000;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewAnnotationSet {
    /// `Entity.path.to.field` -> annotations (replacing the field's annotations as a whole).
    fields: BTreeMap<String, Annotations>,
    /// When sent, must equal the revision's source digest (guards against a set written for
    /// another revision).
    #[serde(default)]
    schema_digest: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

/// The annotation set as a core set, approved (only called for approved documents).
/// `schema` is the logical schema name the revision was imported under (its IR name).
fn core_set(doc: &Value, rev: &Value, schema: &str) -> ApiResult<AnnotationSet> {
    Ok(AnnotationSet {
        schema: schema.to_string(),
        schema_digest: doc["sourceDigest"].as_str().unwrap_or("").to_string(),
        revision: u32::try_from(rev["revision"].as_u64().unwrap_or(0)).unwrap_or(u32::MAX),
        reviewer: doc["approvedBy"].as_str().map(String::from),
        approved: true,
        fields: serde_json::from_value(doc["fields"].clone()).map_err(Problem::internal)?,
    })
}

fn is_approved(doc: &Value) -> bool {
    doc["state"] == "approved"
}

/// Apply the approved annotation sets of schema revision `rev` to `ir`, in approval order
/// (a later set replaces the annotations of the fields it names). Returns the set ids.
pub(crate) async fn apply_approved(
    st: &St,
    rev: &Value,
    ir: &mut SchemaIr,
) -> ApiResult<Vec<String>> {
    let pid = rev["projectId"].as_str().unwrap_or("");
    let mut sets: Vec<Value> = st
        .db
        .list("annset", Some(pid), None, 100_000)
        .await
        .map_err(Problem::internal)?
        .into_iter()
        .filter(|a| a["schemaRevisionId"] == rev["id"] && is_approved(a))
        .collect();
    sets.sort_by(|a, b| {
        (a["approvedAt"].as_u64(), a["id"].as_str())
            .cmp(&(b["approvedAt"].as_u64(), b["id"].as_str()))
    });
    let mut ids = vec![];
    for a in &sets {
        let set = core_set(a, rev, &ir.name)?;
        // Same rule as the CLI: a set applies only to the revision it was reviewed for.
        if set.schema_digest == ir.source_digest {
            let d = set.apply(ir);
            ir.diagnostics.extend(d);
            ids.push(a["id"].as_str().unwrap_or("").to_string());
        }
    }
    Ok(ids)
}

/// Submit an annotation set for a schema revision (Write). It is validated against the
/// revision (every named field must exist) and stays pending until an approver approves it.
pub(crate) async fn create_annotation_set(
    State(st): State<St>,
    h: HeaderMap,
    Path(rid): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    let (rev, _) = scoped(&st, &p, "schema_revision", &rid, Perm::Write).await?;
    let b: NewAnnotationSet = body(&raw)?;
    let digest = rev["sourceDigest"].as_str().unwrap_or("").to_string();
    if b.fields.is_empty() || b.fields.len() > MAX_FIELDS {
        return Err(Problem::invalid(format!(
            "fields must name 1..{MAX_FIELDS} fields"
        )));
    }
    if b.fields.keys().any(|k| k.len() > 1024) {
        return Err(Problem::invalid(
            "field paths must be at most 1024 characters",
        ));
    }
    if b.note.as_ref().is_some_and(|n| n.len() > 2000) {
        return Err(Problem::invalid("note must be at most 2000 characters"));
    }
    if b.schema_digest.as_ref().is_some_and(|d| *d != digest) {
        return Err(Problem::invalid(
            "the annotation set was written for another schema revision (schemaDigest differs)",
        )
        .with_fields(vec![json!(Diagnostic::error(
            "ANNOTATIONS_STALE",
            "/schemaDigest",
            "schemaDigest differs from the revision's sourceDigest",
        ))]));
    }
    let mut probe: SchemaIr =
        serde_json::from_value(rev["ir"].clone()).map_err(Problem::internal)?;
    let check = AnnotationSet {
        schema: probe.name.clone(),
        schema_digest: digest.clone(),
        revision: 0,
        // Structural probe only: the submitter stands in for the reviewer, the stored set stays
        // pending, and `core_set` later takes the reviewer from the real approval.
        reviewer: Some(p.id.clone()),
        approved: true,
        fields: b.fields.clone(),
    };
    let diags = check.apply(&mut probe);
    if !diags.is_empty() {
        return Err(
            Problem::invalid("the annotation set does not fit this schema revision")
                .with_fields(diags.iter().map(|d| json!(d)).collect()),
        );
    }
    let pid = rev["projectId"].as_str().unwrap_or("").to_string();
    let id = new_id("annset");
    let key = match idem_begin(
        &st,
        &p,
        &h,
        &format!("annotation-set:{rid}"),
        &raw,
        "annset",
        &id,
    )
    .await?
    {
        Idem::Replay(r) => return Ok(created(r)),
        Idem::New(k) => k,
    };
    let doc = json!({
        "id": id, "projectId": pid, "schemaId": rev["schemaId"], "schemaRevisionId": rid, "sourceDigest": digest,
        "fields": b.fields, "note": b.note, "state": "pending", "createdBy": p.id, "createdAt": now_ms(),
        "approvedBy": null, "approvedAt": null, "revokedBy": null, "revokedAt": null,
    });
    if let Err(e) = save(&st, "annset", &doc).await {
        idem_release(&st, key).await;
        return Err(e);
    }
    st.audit(
        &pid,
        &p,
        "annotation.submit",
        &id,
        json!({"schemaRevisionId": rid, "sourceDigest": doc["sourceDigest"], "fields": b.fields.len()}),
    )
    .await?;
    Ok(created(doc))
}

pub(crate) async fn list_annotation_sets(
    State(st): State<St>,
    h: HeaderMap,
    Path(rid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (rev, _) = scoped(&st, &p, "schema_revision", &rid, Perm::Read).await?;
    let pid = rev["projectId"].as_str().unwrap_or("").to_string();
    page(
        &st,
        "annset",
        Some(&pid),
        &q,
        |a| a["schemaRevisionId"] == json!(rid),
        Value::clone,
    )
    .await
}

pub(crate) async fn get_annotation_set(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(scoped(&st, &p, "annset", &id, Perm::Read).await?.0))
}

/// Mark the results of every mapping version built on schema revision `rid` stale.
async fn invalidate_dependents(
    st: &St,
    pid: &str,
    rid: &str,
    set: &str,
    what: &str,
) -> ApiResult<Value> {
    let versions = st
        .db
        .list("mapping_version", Some(pid), None, 100_000)
        .await
        .map_err(Problem::internal)?;
    let jobs = st
        .db
        .list("job", Some(pid), None, 100_000)
        .await
        .map_err(Problem::internal)?;
    let mut out = vec![];
    for v in versions.iter().filter(|v| {
        v["sourceSchemaRevisionId"] == json!(rid) || v["targetSchemaRevisionId"] == json!(rid)
    }) {
        let reason = format!(
            "annotation set {set} {what} for schema revision {rid}; type-check, approve and verify a new revision to prove the mapping under the reviewed semantics"
        );
        let (jobs, bundles) = mark_version_stale(
            st,
            pid,
            v["id"].as_str().unwrap_or(""),
            &jobs,
            &reason,
            ("staleAnnotationSetId", set),
        )
        .await?;
        out.push(json!({"mappingVersionId": v["id"], "staleJobs": jobs, "staleBundles": bundles}));
    }
    Ok(json!(out))
}

/// Approve a pending annotation set (Approve; not its author unless self-approval is
/// allowed). Approving an approved set returns it unchanged; a revoked set stays revoked.
pub(crate) async fn approve_annotation_set(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (a, proj) = scoped(&st, &p, "annset", &id, Perm::Approve).await?;
    if is_approved(&a) {
        return Ok(Json(a));
    }
    if a["state"] == "revoked" {
        return Err(Problem::conflict(
            "the annotation set was revoked; submit a new one",
        ));
    }
    if !p.local && a["createdBy"] == json!(p.id) && proj["allowSelfApproval"] != json!(true) {
        return Err(Problem::denied(
            "separation of duties: the author of an annotation set cannot approve it",
        ));
    }
    decide(&st, &p, &a, "approved").await
}

/// Revoke an annotation set (Approve). Revoking a revoked set returns it unchanged.
pub(crate) async fn revoke_annotation_set(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (a, _) = scoped(&st, &p, "annset", &id, Perm::Approve).await?;
    if a["state"] == "revoked" {
        return Ok(Json(a));
    }
    decide(&st, &p, &a, "revoked").await
}

async fn decide(st: &St, p: &Principal, a: &Value, to: &str) -> ApiResult<Json<Value>> {
    let id = a["id"].as_str().unwrap_or("").to_string();
    let was_approved = is_approved(a);
    let by = p.id.clone();
    let updated = st
        .db
        .update("annset", &id, |x| {
            let ok = match to {
                "approved" => x["state"] == "pending",
                _ => x["state"] != "revoked",
            };
            if ok {
                x["state"] = json!(to);
                let (k_by, k_at) = if to == "approved" {
                    ("approvedBy", "approvedAt")
                } else {
                    ("revokedBy", "revokedAt")
                };
                x[k_by] = json!(by);
                x[k_at] = json!(now_ms());
            }
            ok
        })
        .await
        .map_err(Problem::internal)?;
    let Some(doc) = updated else {
        let now = load(st, "annset", &id).await?;
        return if now["state"] == json!(to) {
            Ok(Json(now))
        } else {
            Err(Problem::conflict(format!(
                "the annotation set is {}",
                now["state"].as_str().unwrap_or("closed")
            )))
        };
    };
    let pid = doc["projectId"].as_str().unwrap_or("").to_string();
    let rid = doc["schemaRevisionId"].as_str().unwrap_or("").to_string();
    // Approving adds reviewed semantics; revoking an applied set removes them. Either way
    // existing proofs over that revision no longer reflect the reviewed semantics.
    let stale = if to == "approved" || was_approved {
        invalidate_dependents(st, &pid, &rid, &id, to).await?
    } else {
        json!([])
    };
    st.audit(
        &pid,
        p,
        if to == "approved" {
            "annotation.approve"
        } else {
            "annotation.revoke"
        },
        &id,
        json!({"schemaRevisionId": rid, "sourceDigest": doc["sourceDigest"],
               "staleMappingVersions": stale.as_array().map_or(0, Vec::len)}),
    )
    .await?;
    let mut out = doc;
    out["staleMappingVersions"] = stale;
    Ok(Json(out))
}

// ------------------------------------------------------------------ approved references

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NewApprovedRef {
    /// The referenced document as written in `$ref` (without a `#fragment`).
    uri: String,
    /// `sha256:<hex>` of `text`.
    sha256: String,
    /// The document itself (the server never fetches it).
    text: String,
    #[serde(default)]
    note: Option<String>,
}

fn active(r: &Value) -> bool {
    r.get("revokedAt").is_none_or(Value::is_null)
}

fn ref_view(r: &Value) -> Value {
    r.clone()
}

/// Approve an external document for `$ref` resolution in this project (Manage): its URI, its
/// pinned digest and its text. A digest that does not match the text is rejected.
pub(crate) async fn create_approved_ref(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    raw: Bytes,
) -> ApiResult<Response> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Manage).await?;
    let b: NewApprovedRef = body(&raw)?;
    if b.uri.is_empty()
        || b.uri.len() > 2048
        || b.uri.contains('#')
        || b.uri.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(Problem::invalid(
            "uri must be 1..2048 characters without whitespace or a #fragment",
        ));
    }
    if b.note.as_ref().is_some_and(|n| n.len() > 2000) {
        return Err(Problem::invalid("note must be at most 2000 characters"));
    }
    let max = Limits::for_schema_documents().max_bytes;
    if b.text.len() > max {
        return Err(Problem::limit(format!(
            "the referenced document exceeds {max} bytes"
        )));
    }
    let got = contractlens_core::digest::sha256(b.text.as_bytes());
    if got != b.sha256 {
        return Err(
            Problem::invalid("sha256 does not match the text").with_fields(vec![json!(
                Diagnostic::error(
                    "REF_DIGEST_MISMATCH",
                    "/sha256",
                    format!("the text has digest {got}"),
                )
            )]),
        );
    }
    let existing = st
        .db
        .list("aref", Some(&pid), None, 100_000)
        .await
        .map_err(Problem::internal)?;
    if existing
        .iter()
        .any(|r| r["uri"] == json!(b.uri) && active(r))
    {
        return Err(Problem::conflict(
            "this uri is approved already; revoke it first to pin another digest",
        ));
    }
    let id = new_id("aref");
    let doc = json!({
        "id": id, "projectId": pid, "uri": b.uri, "sha256": got, "textRef": st.cas_put(b.text.as_bytes()).await?,
        "size": b.text.len(), "note": b.note, "approvedBy": p.id, "approvedAt": now_ms(),
        "revokedBy": null, "revokedAt": null,
    });
    save(&st, "aref", &doc).await?;
    st.audit(&pid, &p, "approved_ref.add", &id, json!({"sha256": got}))
        .await?;
    Ok(created(ref_view(&doc)))
}

pub(crate) async fn list_approved_refs(
    State(st): State<St>,
    h: HeaderMap,
    Path(pid): Path<String>,
    Query(q): Query<Page>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    project_with(&st, &p, &pid, Perm::Read).await?;
    page(&st, "aref", Some(&pid), &q, |_| true, ref_view).await
}

pub(crate) async fn get_approved_ref(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    Ok(Json(ref_view(
        &scoped(&st, &p, "aref", &id, Perm::Read).await?.0,
    )))
}

/// Withdraw an approved reference (Manage); new schema revisions no longer resolve it.
pub(crate) async fn revoke_approved_ref(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let (r, _) = scoped(&st, &p, "aref", &id, Perm::Manage).await?;
    if !active(&r) {
        return Ok(Json(ref_view(&r)));
    }
    let by = p.id.clone();
    let doc = st
        .db
        .update("aref", &id, |x| {
            if !active(x) {
                return false;
            }
            x["revokedAt"] = json!(now_ms());
            x["revokedBy"] = json!(by);
            true
        })
        .await
        .map_err(Problem::internal)?;
    let Some(doc) = doc else {
        return Ok(Json(ref_view(&load(&st, "aref", &id).await?)));
    };
    st.audit(
        doc["projectId"].as_str().unwrap_or(""),
        &p,
        "approved_ref.revoke",
        &id,
        json!({"sha256": doc["sha256"]}),
    )
    .await?;
    Ok(Json(ref_view(&doc)))
}

/// Import options of project `pid`: default schema-document limits and its active approved
/// references (text from the content store; an unreadable text cannot match its digest and
/// is reported by the importer as REF_DIGEST_MISMATCH). Returns the references too.
pub(crate) async fn import_options(
    st: &St,
    pid: &str,
    csv_infer: bool,
) -> ApiResult<(ImportOptions, Vec<Value>)> {
    let mut o = ImportOptions::new();
    o.csv_infer = csv_infer;
    let refs: Vec<Value> = st
        .db
        .list("aref", Some(pid), None, 100_000)
        .await
        .map_err(Problem::internal)?
        .into_iter()
        .filter(active)
        .collect();
    for r in &refs {
        let text = st
            .cas_get(r["textRef"].as_str().unwrap_or(""))
            .await
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .unwrap_or_default();
        o.approved_refs.insert(
            r["uri"].as_str().unwrap_or("").to_string(),
            (r["sha256"].as_str().unwrap_or("").to_string(), text),
        );
    }
    Ok((o, refs))
}

/// The approved references a schema IR resolved (remote entities are named `uri#fragment`).
pub(crate) fn used_refs(ir: &SchemaIr, refs: &[Value]) -> Value {
    json!(
        refs.iter()
            .filter(|r| {
                let prefix = format!("{}#", r["uri"].as_str().unwrap_or(""));
                ir.entities.keys().any(|k| k.starts_with(&prefix))
            })
            .map(|r| json!({"id": r["id"], "uri": r["uri"], "sha256": r["sha256"]}))
            .collect::<Vec<_>>()
    )
}
