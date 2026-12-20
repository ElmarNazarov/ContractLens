//! Team-mode isolation over every route of the API document (CL-FR-01, CL-T-01, CL-T-33):
//! a non-member gets 404 on every object of a project before membership and after removal,
//! a Developer gets 403 on approve and manage routes, and an open event stream ends as soon
//! as its reader loses access.
mod support;

use axum::http::StatusCode;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use support::*;

/// Path ids of project A's objects, by the first path segment of a route.
async fn objects(t: &T, a: &str) -> BTreeMap<&'static str, String> {
    let w = Some(a);
    let (pid, mid, rid) = setup_as(
        t,
        w,
        json!({"name": "secret", "allowSelfApproval": true}),
        LOSSY,
    )
    .await;
    let erp = schema_revision(t, w, &pid, "erp").await;
    let schemas = t
        .ok_as(w, "GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let sid = schemas["items"][0]["id"].as_str().unwrap().to_string();
    let v = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rid})),
        )
        .await;
    let vid = v["id"].as_str().unwrap().to_string();
    let vj = verify_as(t, w, &vid).await;
    let vjob = vj["id"].as_str().unwrap().to_string();
    let c = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"], "allowUnverified": true})),
        )
        .await;
    let cjob = c["id"].as_str().unwrap().to_string();
    let c = t.wait_as(w, &cjob).await;
    assert_eq!(c["state"], "succeeded", "{c}");
    let b = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            Some(json!({"verificationJobId": vjob, "allowUnverified": true})),
        )
        .await;
    let comp = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/projects/{pid}/compositions"),
            Some(json!({"name": "chain", "stages": [vid, vid]})),
        )
        .await;
    let ann = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/schema-revisions/{erp}/annotation-sets"),
            Some(json!({"fields": {"Order.id": {"identity": true}}})),
        )
        .await;
    let text = r#"{"type":"string"}"#;
    let aref = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/projects/{pid}/approved-refs"),
            Some(
                json!({"uri": "https://schemas.example/common.json", "text": text,
                        "sha256": contractlens_core::digest::sha256(text.as_bytes())}),
            ),
        )
        .await;
    let areq = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/projects/{pid}/approval-requests"),
            Some(json!({"action": "compile-unverified", "targetId": vid})),
        )
        .await;
    let svp = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/projects/{pid}/service-principals"),
            Some(json!({"name": "ci"})),
        )
        .await;
    let sch = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/schemas/{sid}/revisions"),
            Some(json!({"format": "jsonschema", "text": ORDER_NO_VOID})),
        )
        .await;
    let d = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/projects/{pid}/drift-checks"),
            Some(json!({"fromRevisionId": erp, "toRevisionId": sch["id"]})),
        )
        .await;
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    BTreeMap::from([
        ("projects", pid),
        ("schemas", sid),
        ("schema-revisions", erp),
        ("mappings", mid),
        ("mapping-versions", vid),
        ("verification-jobs", vjob),
        ("compilation-jobs", cjob),
        ("bundles", id(&b)),
        ("compositions", id(&comp["composition"])),
        ("drift-checks", id(&d)),
        ("annotation-sets", id(&ann)),
        ("approved-refs", id(&aref)),
        ("approval-requests", id(&areq)),
        ("service-principals", id(&svp)),
    ])
}

/// Routes not scoped to a project: discovery, the project list and creation, and the
/// signature-authenticated webhook receiver, and the maintenance run for instance operators
/// (403 for everyone else: `retention.rs`).
const UNSCOPED: [&str; 7] = [
    "/v1/capabilities",
    "/v1/toolchains",
    "/v1/worker-pools",
    "/v1/projects",
    "/v1/webhooks/{provider}",
    "/v1/health",
    "/v1/maintenance/run",
];

/// Every scoped operation of the API document with project A's ids substituted. A route
/// whose first segment has no object here fails the test: add it to `objects`.
fn operations(ids: &BTreeMap<&str, String>) -> Vec<(String, String)> {
    let spec: Value = serde_json::from_str(
        &std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../schemas/openapi.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut out = vec![];
    for (path, ops) in spec["paths"].as_object().unwrap() {
        if UNSCOPED.contains(&path.as_str()) {
            continue;
        }
        let seg = path.trim_start_matches("/v1/").split('/').next().unwrap();
        let id = ids.get(seg).unwrap_or_else(|| {
            panic!("isolation table: no object for {path}; add one for /v1/{seg} to objects()")
        });
        let uri = path.replace("{id}", id).replace("{n}", "0");
        assert!(
            !uri.contains('{'),
            "isolation table: unknown parameter in {path}"
        );
        for method in ops.as_object().unwrap().keys() {
            out.push((method.to_uppercase(), uri.clone()));
        }
    }
    assert!(out.len() > 60, "{} operations", out.len());
    out
}

async fn all_not_found(t: &T, who: &str, ops: &[(String, String)], when: &str) {
    for (m, uri) in ops {
        let body = (m != "GET").then(|| json!({}));
        let (s, v) = t.as_(Some(who), m, uri, body).await;
        assert_eq!(
            (s, v["code"].as_str()),
            (StatusCode::NOT_FOUND, Some("NOT_FOUND")),
            "{when}: {who} {m} {uri}: {v}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn cross_project_objects_and_downloads_are_404_and_member_removal_revokes_access() {
    let t = team("isolation", &["alice", "eve", "dave"], json!({})).await;
    let ids = objects(&t, "alice").await;
    let ops = operations(&ids);
    let pid = ids["projects"].clone();

    // Before membership: every object, download and job-creating route is 404.
    all_not_found(&t, "eve", &ops, "before membership").await;

    // As a Reviewer, eve reads them (downloads included).
    add_member(&t, "alice", &pid, "eve", Some("Reviewer")).await;
    for uri in [
        format!("/v1/projects/{pid}"),
        format!("/v1/bundles/{}/download", ids["bundles"]),
        format!(
            "/v1/compilation-jobs/{}/artifacts/0",
            ids["compilation-jobs"]
        ),
        format!(
            "/v1/verification-jobs/{}/obligations",
            ids["verification-jobs"]
        ),
        format!("/v1/annotation-sets/{}", ids["annotation-sets"]),
        format!("/v1/projects/{pid}/jobs"),
        format!("/v1/projects/{pid}/drift-checks"),
    ] {
        let (s, v) = t.as_(Some("eve"), "GET", &uri, None).await;
        assert_eq!(s, StatusCode::OK, "member GET {uri}: {v}");
    }

    // After removal (role null): 404 everywhere again.
    add_member(&t, "alice", &pid, "eve", None).await;
    all_not_found(&t, "eve", &ops, "after removal").await;

    // A Developer writes but neither approves nor manages.
    add_member(&t, "alice", &pid, "dave", Some("Developer")).await;
    let mid = &ids["mappings"];
    let vid = &ids["mapping-versions"];
    let revs = t
        .ok_as(
            Some("dave"),
            "GET",
            &format!("/v1/mappings/{mid}/revisions"),
            None,
        )
        .await;
    let rid = revs["items"][0]["id"].clone();
    for (m, uri, body) in [
        (
            "POST",
            format!("/v1/mappings/{mid}/approve"),
            json!({"revisionId": rid}),
        ),
        (
            "POST",
            format!("/v1/mapping-versions/{vid}/revoke"),
            json!({"reason": "no"}),
        ),
        (
            "POST",
            format!("/v1/annotation-sets/{}/approve", ids["annotation-sets"]),
            json!({}),
        ),
        (
            "POST",
            format!("/v1/annotation-sets/{}/revoke", ids["annotation-sets"]),
            json!({}),
        ),
        (
            "POST",
            format!("/v1/approval-requests/{}/approve", ids["approval-requests"]),
            json!({}),
        ),
        (
            "POST",
            format!("/v1/approval-requests/{}/deny", ids["approval-requests"]),
            json!({}),
        ),
        (
            "POST",
            format!("/v1/projects/{pid}/members"),
            json!({"principal": "dave", "role": "Owner"}),
        ),
        (
            "PATCH",
            format!("/v1/projects/{pid}"),
            json!({"aiConsent": "local"}),
        ),
        (
            "PUT",
            format!("/v1/projects/{pid}/policy"),
            json!({"strictGate": true}),
        ),
        (
            "POST",
            format!("/v1/projects/{pid}/webhooks"),
            json!({"provider": "github", "repository": "a/b", "secretRef": "x"}),
        ),
        (
            "GET",
            format!("/v1/projects/{pid}/webhook-events"),
            Value::Null,
        ),
        (
            "POST",
            format!("/v1/projects/{pid}/approved-refs"),
            json!({"uri": "u", "sha256": "s", "text": ""}),
        ),
        (
            "POST",
            format!("/v1/approved-refs/{}/revoke", ids["approved-refs"]),
            json!({}),
        ),
        ("GET", format!("/v1/projects/{pid}/audit"), Value::Null),
        (
            "GET",
            format!("/v1/projects/{pid}/audit/export"),
            Value::Null,
        ),
    ] {
        let body = (!body.is_null()).then_some(body);
        let (s, v) = t.as_(Some("dave"), m, &uri, body).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "developer {m} {uri}: {v}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn job_event_streams_end_when_access_is_revoked() {
    // No worker: the job stays queued, so only revocation can end the stream.
    let t = app_idle(
        "sserevoke",
        json!({"mode": "team", "auth": team_tokens(&["alice", "bob"])}),
    )
    .await;
    let p = t
        .ok_as(
            Some("alice"),
            "POST",
            "/v1/projects",
            Some(json!({"name": "sse"})),
        )
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    add_member(&t, "alice", &pid, "bob", Some("Reviewer")).await;
    let jid = contractlens_server::db::new_id("job");
    let doc = json!({"id": jid, "projectId": pid, "kind": "verification", "state": "queued", "input": {}, "result": null});
    t.st.db.put("job", &jid, &pid, &doc).await.unwrap();
    t.st.db
        .append_event(&jid, json!({"type": "queued"}))
        .await
        .unwrap();
    let st = t.st.clone();
    let p2 = pid.clone();
    let revoke = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        st.db
            .update("project", &p2, |proj| {
                proj["members"].as_object_mut().unwrap().remove("bob");
                true
            })
            .await
            .unwrap();
    });
    let started = std::time::Instant::now();
    let (s, bytes, _) = tokio::time::timeout(
        std::time::Duration::from_secs(20),
        t.raw(
            "GET",
            &format!("/v1/verification-jobs/{jid}/events"),
            None,
            &[("authorization", bearer("bob").as_str())],
        ),
    )
    .await
    .expect("the stream must end after revocation");
    revoke.await.unwrap();
    assert_eq!(s, StatusCode::OK);
    let raw = String::from_utf8(bytes).unwrap();
    assert!(raw.contains("event: queued"), "{raw}");
    assert!(
        raw.contains("event: end") && raw.contains("access revoked"),
        "{raw}"
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    // Reconnecting is refused like any other request of a non-member.
    let (s, _) = t
        .as_(
            Some("bob"),
            "GET",
            &format!("/v1/verification-jobs/{jid}/events"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}
