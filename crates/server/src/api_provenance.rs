//! Attested provenance of mapping revisions (CL-FR-27, CL-FR-09, CL-FR-32: "mapping decision
//! provenance/approval").
//!
//! A suggestion response is recorded as a `suggestion` document: who asked, its origin
//! (`deterministic` or `model`), the provider and the SHA-256 digest of the rendered draft.
//! The draft text itself is not kept. A new mapping revision may cite a suggestion by id;
//! the server then derives the revision's origin by comparing digests:
//!
//! - the text is the draft unchanged: the suggestion's origin (`deterministic` or `model`);
//! - the text differs: `edited-from:<suggestionId>` (with `suggestionOrigin`);
//! - no suggestion cited: `author` (written or pasted by the principal who saved it; the
//!   server cannot tell more, and says no more).
//!
//! A client never states an origin itself, so a model draft cannot be labelled as anything
//! else. Origin is information for reviewers only: every revision still needs the same
//! separate approval, whatever its origin.
use crate::api::{load, save};
use crate::auth::Principal;
use crate::db::now_ms;
use crate::problem::{ApiResult, Problem};
use crate::state::St;
use serde_json::{Value, json};

/// Digest of a draft or revision text, as stored and compared.
pub(crate) fn text_digest(text: &str) -> String {
    contractlens_core::digest::sha256(text.as_bytes())
}

/// Record a suggestion that was returned to `p` for `mapping`. Returns the draft digest.
pub(crate) async fn record_suggestion(
    st: &St,
    p: &Principal,
    mapping: &Value,
    suggestion_id: &str,
    origin: &str,
    draft: &str,
    provider: &Value,
) -> ApiResult<String> {
    let pid = mapping["projectId"].as_str().unwrap_or("");
    let digest = text_digest(draft);
    let doc = json!({
        "id": suggestion_id, "projectId": pid, "mappingId": mapping["id"], "origin": origin,
        "draftDigest": digest, "provider": provider, "createdBy": p.id, "createdAt": now_ms(),
    });
    save(st, "suggestion", &doc).await?;
    st.audit(
        pid,
        p,
        "mapping.suggest",
        mapping["id"].as_str().unwrap_or(""),
        json!({"suggestionId": suggestion_id, "origin": origin, "draftDigest": digest}),
    )
    .await?;
    Ok(digest)
}

/// The provenance fields of a new revision of `mapping` with `text`, citing `suggestion_id`.
/// A suggestion that does not exist, or belongs to another mapping, is refused (422) without
/// saying which, so a foreign id reveals nothing.
pub(crate) async fn attest(
    st: &St,
    mapping: &Value,
    suggestion_id: Option<&str>,
    text: &str,
) -> ApiResult<Value> {
    let Some(sid) = suggestion_id else {
        return Ok(json!({"origin": "author"}));
    };
    let unknown = || Problem::invalid("suggestionId does not name a suggestion for this mapping");
    let s = match load(st, "suggestion", sid).await {
        Ok(s) => s,
        Err(e) if e.code == "NOT_FOUND" => return Err(unknown()),
        Err(e) => return Err(e),
    };
    if s["mappingId"] != mapping["id"] || s["projectId"] != mapping["projectId"] {
        return Err(unknown());
    }
    let origin = s["origin"].as_str().unwrap_or("deterministic");
    if s["draftDigest"].as_str() == Some(text_digest(text).as_str()) {
        Ok(json!({"origin": origin, "suggestionId": sid}))
    } else {
        Ok(
            json!({"origin": format!("edited-from:{sid}"), "suggestionId": sid, "suggestionOrigin": origin}),
        )
    }
}
