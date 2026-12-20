//! Project policy, settings, approval requests and the domain review of contract weakenings
//! (CL-FR-01, CL-FR-10, CL-FR-34, CL-T-09, CL-T-26).
mod support;

use axum::http::StatusCode;
use serde_json::{Value, json};
use support::*;

fn items(v: &Value) -> &Vec<Value> {
    v["items"].as_array().unwrap()
}

/// The first and only revision of mapping `mid` approved as `who`; returns the version id.
async fn approve(t: &T, who: Option<&str>, mid: &str, rid: &str) -> (StatusCode, Value) {
    t.as_(
        who,
        "POST",
        &format!("/v1/mappings/{mid}/approve"),
        Some(json!({"revisionId": rid})),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn policy_changes_are_versioned_hashed_and_audited() {
    let t = team("policy", &["alice", "adam", "bob"], json!({})).await;
    let (pid, mid, rid) = setup_as(&t, Some("alice"), json!({"name": "p"}), LOSSY).await;
    add_member(&t, "alice", &pid, "adam", Some("Admin")).await;
    add_member(&t, "alice", &pid, "bob", Some("Developer")).await;
    let url = format!("/v1/projects/{pid}/policy");
    let p1 = t.ok_as(Some("bob"), "GET", &url, None).await;
    assert_eq!(p1["version"], 1, "{p1}");
    assert_eq!(p1["requireVerified"], true);
    assert_eq!(p1["strictGate"], false);
    assert_eq!(p1["aiConsent"], "off");
    assert_eq!(p1["retention"]["auditDays"], 90);
    let h1 = p1["hash"].as_str().unwrap().to_string();
    assert!(h1.starts_with("sha256:"), "{h1}");

    // Owner or Admin; a Developer cannot change the policy.
    let (s, _) = t
        .as_(Some("bob"), "PUT", &url, Some(json!({"strictGate": true})))
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let p2 = t
        .ok_as(
            Some("adam"),
            "PUT",
            &url,
            Some(json!({"baseVersion": 1, "requireVerified": false,
                        "retention": {"evidenceDays": 10, "rawDays": 2, "auditDays": 365}})),
        )
        .await;
    assert_eq!(p2["version"], 2, "{p2}");
    assert_ne!(p2["hash"], json!(h1));
    assert_eq!(p2["requireVerified"], false);
    assert_eq!(p2["retention"]["auditDays"], 365);
    // A stale base version, an unknown member and an Admin touching Owner-only fields fail.
    let (s, _) = t
        .as_(
            Some("adam"),
            "PUT",
            &url,
            Some(json!({"baseVersion": 1, "strictGate": true})),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, _) = t
        .as_(Some("adam"), "PUT", &url, Some(json!({"strict": true})))
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _) = t
        .as_(
            Some("adam"),
            "PUT",
            &url,
            Some(json!({"domainReviewers": ["adam"]})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // An unchanged value is no new version.
    let same = t
        .ok_as(
            Some("adam"),
            "PUT",
            &url,
            Some(json!({"requireVerified": false})),
        )
        .await;
    assert_eq!(same["version"], 2);
    let versions = t
        .ok_as(Some("bob"), "GET", &format!("{url}/versions"), None)
        .await;
    assert_eq!(items(&versions).len(), 1, "{versions}");
    let v2 = &items(&versions)[0];
    assert_eq!(v2["version"], 2);
    assert_eq!(v2["hash"], p2["hash"]);
    assert_eq!(
        v2["changes"]["requireVerified"],
        json!({"from": true, "to": false})
    );
    let audit = audit_export(&t, Some("alice"), &pid).await;
    let pol: Vec<&Value> = audit
        .iter()
        .filter(|a| a["action"] == "project.policy")
        .collect();
    assert_eq!(pol.len(), 1, "{audit:?}");
    assert_eq!(pol[0]["details"]["version"], 2);
    assert_eq!(pol[0]["principal"], "adam");

    // Jobs and bundles record the policy they were admitted under.
    let (_, v) = approve(&t, Some("adam"), &mid, &rid).await;
    let vid = v["id"].as_str().unwrap();
    let j = verify_as(&t, Some("alice"), vid).await;
    assert_eq!(j["policyVersion"], 2, "{j}");
    assert_eq!(j["policyHash"], p2["hash"]);
    // requireVerified=false: a writer may export explicitly unverified; it stays unverified.
    let c = t
        .ok_as(
            Some("bob"),
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"], "allowUnverified": true})),
        )
        .await;
    let c = t.wait_as(Some("bob"), c["id"].as_str().unwrap()).await;
    assert_eq!(c["policyHash"], p2["hash"]);
    let b = t
        .ok_as(
            Some("bob"),
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            Some(json!({"verificationJobId": j["id"], "allowUnverified": true})),
        )
        .await;
    assert_eq!(b["policyHash"], p2["hash"], "{b}");
    assert_eq!(b["unverified"], true);
    // Restoring the gate does not change existing results, and relaxing never verified them.
    t.ok_as(
        Some("adam"),
        "PUT",
        &url,
        Some(json!({"requireVerified": true})),
    )
    .await;
    let a = t
        .ok_as(
            Some("bob"),
            "GET",
            &format!(
                "/v1/compilation-jobs/{}/artifacts",
                c["id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    assert_eq!(a["unverified"], true, "{a}");
    let (s, e) = t
        .as_(
            Some("bob"),
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"], "allowUnverified": true})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{e}");
    // requireSignature: a server without a signing key exports no bundle at all.
    t.ok_as(
        Some("adam"),
        "PUT",
        &url,
        Some(json!({"requireSignature": true})),
    )
    .await;
    let (s, e) = t
        .as_(
            Some("alice"),
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            Some(json!({"verificationJobId": j["id"], "allowUnverified": true})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{e}");
    assert!(
        e["detail"].as_str().unwrap().contains("signed bundles"),
        "{e}"
    );
    // strictGate: not even an approver exports unverified.
    t.ok_as(Some("adam"), "PUT", &url, Some(json!({"strictGate": true})))
        .await;
    let (s, e) = t
        .as_(
            Some("alice"),
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"], "allowUnverified": true})),
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("POLICY_DENIED")),
        "{e}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn project_settings_map_legacy_consent_and_guard_self_approval() {
    let t = team("settings", &["alice", "adam", "bob"], json!({})).await;
    let p = t
        .ok_as(
            Some("alice"),
            "POST",
            "/v1/projects",
            Some(json!({"name": "s", "aiConsent": true})),
        )
        .await;
    assert_eq!(p["aiConsent"], "local", "{p}");
    let pid = p["id"].as_str().unwrap().to_string();
    add_member(&t, "alice", &pid, "adam", Some("Admin")).await;
    add_member(&t, "alice", &pid, "bob", Some("Developer")).await;
    let url = format!("/v1/projects/{pid}");
    let v = t
        .ok_as(
            Some("adam"),
            "PATCH",
            &url,
            Some(json!({"aiConsent": "external"})),
        )
        .await;
    assert_eq!(v["aiConsent"], "external");
    let v = t
        .ok_as(
            Some("adam"),
            "PATCH",
            &url,
            Some(json!({"aiConsent": false})),
        )
        .await;
    assert_eq!(v["aiConsent"], "off");
    for (who, body, status) in [
        (
            "adam",
            json!({"allowSelfApproval": true}),
            StatusCode::FORBIDDEN,
        ),
        ("bob", json!({"aiConsent": "local"}), StatusCode::FORBIDDEN),
        (
            "adam",
            json!({"aiConsent": "cloud"}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            "adam",
            json!({"name": "renamed"}),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let (s, e) = t.as_(Some(who), "PATCH", &url, Some(body.clone())).await;
        assert_eq!(s, status, "{who} {body}: {e}");
    }
    let v = t
        .ok_as(
            Some("alice"),
            "PATCH",
            &url,
            Some(json!({"allowSelfApproval": true})),
        )
        .await;
    assert_eq!(v["allowSelfApproval"], true);
    let got = t.ok_as(Some("bob"), "GET", &url, None).await;
    assert_eq!(
        (
            got["aiConsent"].as_str(),
            got["allowSelfApproval"].as_bool()
        ),
        (Some("off"), Some(true))
    );
    let audit = audit_export(&t, Some("alice"), &pid).await;
    // Ordered by policy version (events of one millisecond have no defined order).
    let mut policy: Vec<&Value> = audit
        .iter()
        .filter(|a| a["action"] == "project.policy")
        .collect();
    policy.sort_by_key(|a| a["details"]["version"].as_u64());
    let changes: Vec<&Value> = policy.iter().map(|a| &a["details"]["changes"]).collect();
    assert_eq!(changes.len(), 3, "{audit:?}");
    assert_eq!(
        changes[0]["aiConsent"],
        json!({"from": "local", "to": "external"})
    );
    assert_eq!(
        changes[1]["aiConsent"],
        json!({"from": "external", "to": "off"})
    );
    assert_eq!(
        changes[2]["allowSelfApproval"],
        json!({"from": false, "to": true})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn withdrawing_ai_consent_blocks_model_suggestions() {
    use axum::response::IntoResponse;
    use axum::routing::{get, post};
    // A worker whose provider runs inside the deployment, so "local" consent admits it.
    let fake = axum::Router::new()
        .route(
            "/health",
            get(|| async {
                axum::Json(json!({"status": "ok", "provider": "fake", "locality": "local"}))
            }),
        )
        .route(
            "/v1/suggest",
            post(|| async {
                axum::Json(json!({"draft": LOSSY, "provider": "fake", "redactions": 0}))
                    .into_response()
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    let t = app_idle("consent", json!({"aiWorkerUrl": format!("http://{addr}")})).await;
    let (pid, mid, _) =
        setup_as(&t, None, json!({"name": "ai", "aiConsent": "local"}), LOSSY).await;
    let ask = json!({"source": "erp#Order", "target": "acc#Invoice", "useModel": true});
    let url = format!("/v1/mappings/{mid}/suggestions");
    let v = t.ok("POST", &url, Some(ask.clone())).await;
    assert_eq!(v["origin"], "model", "{v}");
    t.ok(
        "PATCH",
        &format!("/v1/projects/{pid}"),
        Some(json!({"aiConsent": "off"})),
    )
    .await;
    // The next request already sees the withdrawal.
    let (s, e) = t.as_(None, "POST", &url, Some(ask)).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("POLICY_DENIED")),
        "{e}"
    );
}

/// A team project where bob (Developer) wrote and alice approved a LOSSY version.
async fn requests_project(name: &str, extra: Value) -> (T, String, String, String) {
    let t = team(name, &["alice", "bob", "carol"], extra).await;
    let (pid, mid, rid) = setup_as(&t, Some("alice"), json!({"name": "r"}), LOSSY).await;
    add_member(&t, "alice", &pid, "bob", Some("Developer")).await;
    add_member(&t, "alice", &pid, "carol", Some("Reviewer")).await;
    let (_, v) = approve(&t, Some("carol"), &mid, &rid).await;
    (t, pid, mid, v["id"].as_str().unwrap().to_string())
}

async fn request(t: &T, who: &str, pid: &str, action: &str, target: &str) -> Value {
    t.ok_as(
        Some(who),
        "POST",
        &format!("/v1/projects/{pid}/approval-requests"),
        Some(json!({"action": action, "targetId": target, "ttlSeconds": 600, "reason": "pilot"})),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_approval_request_cannot_authorize_a_compile() {
    let (t, pid, _, vid) = requests_project("apexpire", json!({})).await;
    let compile = |req: Option<&Value>| {
        let mut b = json!({"targets": ["python"], "allowUnverified": true});
        if let Some(r) = req {
            b["approvalRequestId"] = r["id"].clone();
        }
        b
    };
    let url = format!("/v1/mapping-versions/{vid}/compile");
    // A Developer cannot export unverified on their own.
    let (s, e) = t.as_(Some("bob"), "POST", &url, Some(compile(None))).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{e}");
    let r = request(&t, "bob", &pid, "compile-unverified", &vid).await;
    assert_eq!(r["state"], "pending", "{r}");
    assert!(r["targetDigest"].as_str().unwrap().starts_with("sha256:"));
    // Pending does not authorize; the requester cannot approve; an approver can, idempotently.
    let (s, e) = t
        .as_(Some("bob"), "POST", &url, Some(compile(Some(&r))))
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    let ap = format!(
        "/v1/approval-requests/{}/approve",
        r["id"].as_str().unwrap()
    );
    let (s, _) = t.as_(Some("bob"), "POST", &ap, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let a1 = t.ok_as(Some("carol"), "POST", &ap, None).await;
    let a2 = t.ok_as(Some("carol"), "POST", &ap, None).await;
    assert_eq!(
        (a1["state"].as_str(), a1["approvedBy"].as_str()),
        (Some("approved"), Some("carol"))
    );
    assert_eq!(a1["approvedAt"], a2["approvedAt"]);
    let j = t
        .ok_as(Some("bob"), "POST", &url, Some(compile(Some(&r))))
        .await;
    assert_eq!(j["kind"], "compile", "{j}");

    // Once expired, the same approval authorizes nothing.
    let rid = r["id"].as_str().unwrap();
    t.st.db
        .update("apreq", rid, |x| {
            x["expiresAt"] = json!(1);
            true
        })
        .await
        .unwrap();
    let (s, e) = t
        .as_(Some("bob"), "POST", &url, Some(compile(Some(&r))))
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    assert!(e["detail"].as_str().unwrap().contains("expired"), "{e}");
    let got = t
        .ok_as(
            Some("bob"),
            "GET",
            &format!("/v1/approval-requests/{rid}"),
            None,
        )
        .await;
    assert_eq!(
        (got["state"].as_str(), got["expired"].as_bool()),
        (Some("expired"), Some(true))
    );
    // An expired pending request cannot be approved any more.
    let r2 = request(&t, "bob", &pid, "compile-unverified", &vid).await;
    let r2id = r2["id"].as_str().unwrap();
    t.st.db
        .update("apreq", r2id, |x| {
            x["expiresAt"] = json!(1);
            true
        })
        .await
        .unwrap();
    let (s, _) = t
        .as_(
            Some("carol"),
            "POST",
            &format!("/v1/approval-requests/{r2id}/approve"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let audit = audit_export(&t, Some("alice"), &pid).await;
    let acts: Vec<&str> = audit
        .iter()
        .map(|a| a["action"].as_str().unwrap())
        .collect();
    assert!(
        acts.contains(&"approval.request") && acts.contains(&"approval.approve"),
        "{acts:?}"
    );
    let cu = audit
        .iter()
        .find(|a| a["action"] == "compile.unverified")
        .unwrap();
    assert_eq!(cu["details"]["approvalRequestId"], json!(rid), "{cu}");
}

#[tokio::test(flavor = "multi_thread")]
async fn approval_request_bound_to_a_digest_is_rejected_for_another_target() {
    let (t, pid, mid, vid) = requests_project("apbound", json!({})).await;
    // A second version of the same mapping (another digest).
    let r2 = t
        .ok_as(
            Some("bob"),
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": ID_ONLY})),
        )
        .await;
    let (s, v2) = approve(&t, Some("carol"), &mid, r2["id"].as_str().unwrap()).await;
    assert_eq!(s, StatusCode::CREATED, "{v2}");
    let vid2 = v2["id"].as_str().unwrap().to_string();
    let r = request(&t, "bob", &pid, "compile-unverified", &vid).await;
    let id = r["id"].as_str().unwrap().to_string();
    t.ok_as(
        Some("carol"),
        "POST",
        &format!("/v1/approval-requests/{id}/approve"),
        None,
    )
    .await;
    let body = json!({"targets": ["python"], "allowUnverified": true, "approvalRequestId": id});
    let (s, e) = t
        .as_(
            Some("bob"),
            "POST",
            &format!("/v1/mapping-versions/{vid2}/compile"),
            Some(body),
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    // ... nor for another action on the right target.
    let vj = verify_as(&t, Some("bob"), &vid).await;
    let (s, e) = t
        .as_(
            Some("bob"),
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            Some(json!({"verificationJobId": vj["id"], "allowUnverified": true, "approvalRequestId": id})),
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    // A denied request stays denied and never authorizes.
    let d = request(&t, "bob", &pid, "bundle-unverified", &vid).await;
    let did = d["id"].as_str().unwrap();
    let den = t
        .ok_as(
            Some("carol"),
            "POST",
            &format!("/v1/approval-requests/{did}/deny"),
            Some(json!({"note": "no"})),
        )
        .await;
    assert_eq!(den["state"], "denied");
    let (s, _) = t
        .as_(
            Some("carol"),
            "POST",
            &format!("/v1/approval-requests/{did}/approve"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    let (s, e) = t
        .as_(
            Some("bob"),
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            Some(json!({"verificationJobId": vj["id"], "allowUnverified": true, "approvalRequestId": did})),
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    // Requests are idempotent by key, and unknown actions are rejected.
    let key = [
        ("idempotency-key", "k1"),
        ("authorization", "Bearer bob-token"),
    ];
    let b = json!({"action": "bundle-unverified", "targetId": vid});
    let (_, one, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/approval-requests"),
            Some(b.clone()),
            &key,
        )
        .await;
    let (_, two, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/approval-requests"),
            Some(b),
            &key,
        )
        .await;
    assert_eq!(one["id"], two["id"]);
    let (s, _) = t
        .as_(
            Some("bob"),
            "POST",
            &format!("/v1/projects/{pid}/approval-requests"),
            Some(json!({"action": "deploy", "targetId": vid})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test(flavor = "multi_thread")]
async fn weakening_revisions_need_a_domain_reviewer_who_is_not_the_author() {
    let t = team(
        "weaken",
        &["alice", "carol", "rita", "finance", "dora"],
        json!({}),
    )
    .await;
    let (pid, mid, rid) = setup_as(
        &t,
        Some("alice"),
        json!({"name": "w", "allowSelfApproval": true}),
        LOSSY,
    )
    .await;
    for (n, r) in [
        ("carol", "Reviewer"),
        ("rita", "Reviewer"),
        ("finance", "Reviewer"),
        ("dora", "Admin"),
    ] {
        add_member(&t, "alice", &pid, n, Some(r)).await;
    }
    let (s, v1) = approve(&t, Some("carol"), &mid, &rid).await;
    assert_eq!(s, StatusCode::CREATED, "{v1}");
    assert_eq!(v1["weakenings"], json!([]), "{v1}");
    // dora (Admin) writes the equivalence paid ~ void and may self-approve ordinary
    // revisions...
    let r2 = t
        .ok_as(
            Some("dora"),
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": FIXED})),
        )
        .await;
    let r2 = r2["id"].as_str().unwrap().to_string();
    // ...but not a weakening, even with allowSelfApproval.
    let (s, e) = approve(&t, Some("dora"), &mid, &r2).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    let listed = e["errors"].as_array().unwrap();
    assert_eq!(listed.len(), 1, "{e}");
    assert_eq!(
        (listed[0]["kind"].as_str(), listed[0]["at"].as_str()),
        (Some("equivalence_widened"), Some("/preserve/status"))
    );
    assert!(
        e["detail"]
            .as_str()
            .unwrap()
            .contains("equivalence_widened at /preserve/status"),
        "{e}"
    );
    // Designated domain reviewers only (Owner-managed); the lossPolicy reviewer name grants
    // nothing: "finance" is named in the mapping text itself.
    t.ok_as(
        Some("alice"),
        "PUT",
        &format!("/v1/projects/{pid}/policy"),
        Some(json!({"domainReviewers": ["rita"]})),
    )
    .await;
    for who in ["finance", "carol", "alice"] {
        let (s, e) = approve(&t, Some(who), &mid, &r2).await;
        assert_eq!(
            (s, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
            "{who}: {e}"
        );
    }
    let (s, v2) = approve(&t, Some("rita"), &mid, &r2).await;
    assert_eq!(s, StatusCode::CREATED, "{v2}");
    assert_eq!(v2["baseVersionId"], v1["id"]);
    assert_eq!(v2["weakenings"][0]["kind"], "equivalence_widened");
    assert_eq!(v2["domainReview"]["by"], "rita");
    let audit = audit_export(&t, Some("alice"), &pid).await;
    let ap = audit
        .iter()
        .find(|a| a["action"] == "mapping.approve" && a["target"] == v2["id"])
        .unwrap();
    assert_eq!(
        ap["details"]["weakenings"],
        json!([{"kind": "equivalence_widened", "at": "/preserve/status"}]),
        "{ap}"
    );
    // Going back to the stricter contract weakens nothing.
    let r3 = t
        .ok_as(
            Some("dora"),
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": LOSSY})),
        )
        .await;
    let (s, v3) = approve(&t, Some("dora"), &mid, r3["id"].as_str().unwrap()).await;
    assert_eq!(s, StatusCode::CREATED, "{v3}");
    assert_eq!(v3["weakenings"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn loss_acceptance_request_authorizes_a_weakening_approval() {
    let (t, pid, mid, _) = requests_project("lossacc", json!({})).await;
    let r2 = t
        .ok_as(
            Some("bob"),
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": FIXED})),
        )
        .await;
    let r2 = r2["id"].as_str().unwrap().to_string();
    t.ok_as(
        Some("alice"),
        "PUT",
        &format!("/v1/projects/{pid}/policy"),
        Some(json!({"domainReviewers": ["carol"], "allowSelfApproval": true})),
    )
    .await;
    // alice approves mappings but is no domain reviewer.
    let (s, e) = approve(&t, Some("alice"), &mid, &r2).await;
    assert_eq!(e["code"], "APPROVAL_REQUIRED", "{s} {e}");
    let req = request(&t, "bob", &pid, "loss-acceptance", &r2).await;
    assert_eq!(req["weakenings"][0]["kind"], "equivalence_widened", "{req}");
    let rid = req["id"].as_str().unwrap().to_string();
    // Its author cannot accept it, even with allowSelfApproval; nor a non-reviewer.
    let ap = format!("/v1/approval-requests/{rid}/approve");
    let (s, _) = t.as_(Some("alice"), "POST", &ap, None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    t.ok_as(Some("carol"), "POST", &ap, None).await;
    let (s, v) = t
        .as_(
            Some("alice"),
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": r2, "approvalRequestId": rid})),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["domainReview"]["via"], "approvalRequest");
    assert_eq!(v["domainReview"]["by"], "carol");
    // A revision that weakens nothing needs no loss acceptance.
    let r3 = t
        .ok_as(
            Some("bob"),
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": FIXED.replace("finance", "ops")})),
        )
        .await;
    let (s, e) = t
        .as_(
            Some("bob"),
            "POST",
            &format!("/v1/projects/{pid}/approval-requests"),
            Some(json!({"action": "loss-acceptance", "targetId": r3["id"]})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_mode_requires_reverification() {
    let t = app("modechange", json!({})).await;
    let (_, mid, rid) = setup_as(&t, None, json!({"name": "m"}), ID_ONLY).await;
    let v1 = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rid})),
        )
        .await;
    let v1 = v1["id"].as_str().unwrap().to_string();
    let j1 = verify_as(&t, None, &v1).await;
    assert_eq!(j1["result"]["verdict"], "verified", "{j1}");
    // The same mapping as a bijection: a new contract (mode changed), approved explicitly. A
    // bijection needs closed records, so the open ones are closed by reviewed domain rules.
    let bij = ID_ONLY.replace(
        "mode: preserve_selected\npreserve: [id]\n",
        "mode: bijective\ndomain:\n  $: {closed: true}\ntargetDomain:\n  $: {closed: true}\nlossPolicy: {reviewer: domain-owner}\n",
    );
    let r2 = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": bij})),
        )
        .await;
    assert_eq!(r2["ok"], true, "{r2}");
    let v2 = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": r2["id"]})),
        )
        .await;
    assert!(
        v2["weakenings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|w| w["kind"] == "mode_changed"),
        "{v2}"
    );
    let v2 = v2["id"].as_str().unwrap().to_string();
    let gate_closed = async |extra: Value| {
        let (s, e) = t
            .as_(
                None,
                "POST",
                &format!("/v1/mapping-versions/{v2}/compile"),
                Some(json!({"targets": ["python"]})),
            )
            .await;
        assert_eq!(
            (s, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
            "compile: {e}"
        );
        let (s, e) = t
            .as_(
                None,
                "POST",
                &format!("/v1/mapping-versions/{v2}/bundle"),
                Some(extra),
            )
            .await;
        assert!(
            s == StatusCode::CONFLICT && e["code"] == "APPROVAL_REQUIRED",
            "bundle: {s} {e}"
        );
    };
    gate_closed(json!({})).await;
    // The proof of the old contract does not carry over to the new version.
    let (s, e) = t
        .as_(
            None,
            "POST",
            &format!("/v1/mapping-versions/{v2}/bundle"),
            Some(json!({"verificationJobId": j1["id"]})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    // A verification that does not end `verified` keeps the gate closed.
    let j2 = verify_as(&t, None, &v2).await;
    assert_eq!(j2["state"], "succeeded", "{j2}");
    assert_ne!(j2["result"]["verdict"], "verified", "{j2}");
    gate_closed(json!({"verificationJobId": j2["id"]})).await;
    // The old version keeps its own proof.
    let c = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{v1}/compile"),
            Some(json!({"targets": ["python"]})),
        )
        .await;
    assert_eq!(c["input"]["verificationJobId"], j1["id"]);
}
