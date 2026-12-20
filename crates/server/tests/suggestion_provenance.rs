//! Server-attested provenance of mapping revisions (CL-FR-27, CL-FR-09, CL-FR-32): a
//! suggestion is recorded with the digest of its draft; a revision that cites it gets its
//! origin from the server ("deterministic" or "model" when the text is the draft unchanged,
//! "edited-from:<id>" otherwise, "author" without a suggestion). A client cannot claim an
//! origin, and a model-origin revision still needs the usual separate approval.
mod support;

use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::{Value, json};
use support::*;

async fn setup(t: &T, mapping: &str) -> (String, String, String) {
    setup_as(t, None, json!({"name": "p"}), mapping).await
}

/// A target with the same field names as ORDER, so that the drafted mapping type-checks.
const COPY: &str = r#"{"title":"Copy","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}"#;
const COPY_MAPPING: &str = "apiVersion: contractlens.io/v1\nname: order-copy\nsource: erp#Order\ntarget: copy#Copy\nmode: preserve_selected\npreserve: [id]\nmapping:\n  id: {op: field, path: id}\n  status: {op: field, path: status}\n";

async fn suggest(t: &T, who: Option<&str>, mid: &str, use_model: bool) -> Value {
    t.ok_as(
        who,
        "POST",
        &format!("/v1/mappings/{mid}/suggestions"),
        Some(json!({"source": "erp#Order", "target": "acc#Invoice", "useModel": use_model})),
    )
    .await
}

async fn audits(t: &T, pid: &str, action: &str) -> Vec<Value> {
    t.st.db
        .list("audit", Some(pid), None, 100_000)
        .await
        .unwrap()
        .into_iter()
        .filter(|a| a["action"] == action)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_saved_unchanged_is_attested_with_its_suggestion_origin() {
    let t = app("prov-det", json!({})).await;
    let (pid, mid, _) = setup(&t, LOSSY).await;
    let s = suggest(&t, None, &mid, false).await;
    let sid = s["suggestionId"].as_str().unwrap().to_string();
    assert_eq!(s["origin"], "deterministic");
    assert_eq!(
        s["stored"],
        json!(false),
        "the draft is never stored as a revision"
    );
    assert!(
        s["draftDigest"].as_str().unwrap().starts_with("sha256:"),
        "{s}"
    );
    let draft = s["draft"].as_str().unwrap().to_string();

    let rev = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": draft, "suggestionId": sid})),
        )
        .await;
    assert_eq!(rev["origin"], "deterministic", "{rev}");
    assert_eq!(rev["suggestionId"], json!(sid));

    // The listing (what the review screen reads) shows the attested origin too.
    let list = t
        .ok("GET", &format!("/v1/mappings/{mid}/revisions"), None)
        .await;
    let listed = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == rev["id"])
        .unwrap()
        .clone();
    assert_eq!(listed["origin"], "deterministic");
    assert_eq!(listed["suggestionId"], json!(sid));

    // Both the suggestion and the revision that cites it are audited.
    let sug = audits(&t, &pid, "mapping.suggest").await;
    assert_eq!(sug.len(), 1, "{sug:?}");
    assert_eq!(sug[0]["details"]["suggestionId"], json!(sid));
    assert_eq!(sug[0]["details"]["origin"], "deterministic");
    let revs = audits(&t, &pid, "mapping.revision").await;
    let last = revs
        .iter()
        .find(|a| a["details"]["revision"] == rev["id"])
        .unwrap();
    assert_eq!(last["details"]["origin"], "deterministic");
    assert_eq!(last["details"]["suggestionId"], json!(sid));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edited_draft_is_attested_as_edited_from_its_suggestion() {
    let t = app("prov-edit", json!({})).await;
    let (_, mid, _) = setup(&t, LOSSY).await;
    let s = suggest(&t, None, &mid, false).await;
    let sid = s["suggestionId"].as_str().unwrap();
    let edited = format!("{}# reviewed by hand\n", s["draft"].as_str().unwrap());
    let rev = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": edited, "suggestionId": sid})),
        )
        .await;
    assert_eq!(rev["origin"], json!(format!("edited-from:{sid}")), "{rev}");
    assert_eq!(rev["suggestionId"], json!(sid));
    assert_eq!(rev["suggestionOrigin"], "deterministic");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_suggestion_the_origin_is_the_author_and_cannot_be_claimed() {
    let t = app("prov-author", json!({})).await;
    let (_, mid, rid) = setup(&t, LOSSY).await;
    let first = t
        .ok("GET", &format!("/v1/mappings/{mid}/revisions"), None)
        .await;
    let first = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == json!(rid))
        .unwrap()
        .clone();
    assert_eq!(first["origin"], "author", "{first}");
    assert!(first.get("suggestionId").is_none_or(Value::is_null));

    let rev = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": ID_ONLY})),
        )
        .await;
    assert_eq!(rev["origin"], "author");

    // A client-supplied origin is not part of the request: rejected, never stored.
    let (s, v) = t
        .as_(
            None,
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": ID_ONLY, "origin": "human"})),
        )
        .await;
    assert_eq!(s.as_u16(), 422, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_suggestion_of_another_mapping_or_an_unknown_one_is_refused() {
    let t = app("prov-foreign", json!({})).await;
    let (pid, mid, _) = setup(&t, LOSSY).await;
    let other = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": ID_ONLY.replace("name: order-invoice", "name: other")})),
        )
        .await;
    let other_mid = other["mapping"]["id"].as_str().unwrap();
    let s = suggest(&t, None, other_mid, false).await;
    for sid in [
        s["suggestionId"].as_str().unwrap(),
        "sug_000000000000deadbeef",
    ] {
        let (code, v) = t
            .as_(
                None,
                "POST",
                &format!("/v1/mappings/{mid}/revisions"),
                Some(json!({"text": s["draft"], "suggestionId": sid})),
            )
            .await;
        assert_eq!(code.as_u16(), 422, "{sid}: {v}");
        assert_eq!(v["code"], "INVALID_INPUT");
        assert!(
            v["detail"].as_str().unwrap().contains("for this mapping"),
            "{v}"
        );
    }
    // A new mapping has no suggestion of its own yet.
    let (code, _) = t
        .as_(
            None,
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": ID_ONLY.replace("name: order-invoice", "name: third"), "suggestionId": s["suggestionId"]})),
        )
        .await;
    assert_eq!(code.as_u16(), 422);
}

/// A fake AI worker that reports a local provider and returns no extra candidates.
async fn fake_worker() -> String {
    let app = Router::new()
        .route(
            "/health",
            get(|| async {
                Json(json!({"status": "ok", "provider": "fake", "locality": "local"}))
            }),
        )
        .route(
            "/v1/{*rest}",
            post(|| async { Json(json!({"provider": "fake", "ranking": [], "candidates": []})) }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    format!("http://{addr}")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_origin_revision_still_needs_a_separate_approver() {
    let url = fake_worker().await;
    let t = team(
        "prov-model",
        &["owner", "dev", "rev"],
        json!({"aiWorkerUrl": url}),
    )
    .await;
    let (pid, _, _) = setup_as(
        &t,
        Some("owner"),
        json!({"name": "p", "aiConsent": "local"}),
        LOSSY,
    )
    .await;
    t.ok_as(
        Some("owner"),
        "POST",
        &format!("/v1/projects/{pid}/schemas"),
        Some(json!({"name": "copy", "format": "jsonschema", "text": COPY})),
    )
    .await;
    let m = t
        .ok_as(
            Some("owner"),
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": COPY_MAPPING})),
        )
        .await;
    let mid = m["mapping"]["id"].as_str().unwrap().to_string();
    for (who, role) in [("dev", "Developer"), ("rev", "Reviewer")] {
        add_member(&t, "owner", &pid, who, Some(role)).await;
    }
    let s = t
        .ok_as(
            Some("dev"),
            "POST",
            &format!("/v1/mappings/{mid}/suggestions"),
            Some(json!({"source": "erp#Order", "target": "copy#Copy", "useModel": true})),
        )
        .await;
    assert_eq!(s["origin"], "model", "{s}");
    let rev = t
        .ok_as(
            Some("dev"),
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": s["draft"], "suggestionId": s["suggestionId"]})),
        )
        .await;
    assert_eq!(rev["origin"], "model", "{rev}");
    assert_eq!(rev["createdBy"], "dev");
    if rev["ok"] != json!(true) {
        // The draft must type-check for the approval half of this test.
        panic!("the model draft does not type-check: {rev}");
    }

    // Its author cannot approve it (separation of duties holds for model drafts too).
    let (code, v) = t
        .as_(
            Some("dev"),
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rev["id"]})),
        )
        .await;
    assert_eq!(code.as_u16(), 403, "{v}");
    assert_eq!(v["code"], "POLICY_DENIED");

    // A reviewer approves with a note; the version keeps the attested origin.
    let ver = t
        .ok_as(
            Some("rev"),
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rev["id"], "note": "checked against the ERP docs"})),
        )
        .await;
    assert_eq!(ver["origin"], "model", "{ver}");
    assert_eq!(ver["suggestionId"], s["suggestionId"]);
    assert_eq!(ver["note"], "checked against the ERP docs");
    assert_eq!(ver["approvedBy"], "rev");
    let approvals = audits(&t, &pid, "mapping.approve").await;
    assert_eq!(approvals.last().unwrap()["details"]["origin"], "model");
}
