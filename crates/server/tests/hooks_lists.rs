//! Native GitLab webhooks (CL-FR-36) and the project-wide list endpoints of the web console
//! (drift checks, webhook deliveries, jobs, bundles of a version), with their isolation.
mod support;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use support::*;
use tower::ServiceExt;

async fn gitlab(t: &T, token: &str, uuid: &str, body: &Value) -> (StatusCode, Value) {
    let r = Request::builder()
        .method("POST")
        .uri("/v1/webhooks/gitlab")
        .header("x-gitlab-token", token)
        .header("x-gitlab-event-uuid", uuid)
        .header("x-gitlab-event", "Push Hook")
        .body(Body::from(body.to_string()))
        .unwrap();
    let r = t.app.clone().oneshot(r).await.unwrap();
    let s = r.status();
    let b = r.into_body().collect().await.unwrap().to_bytes();
    (s, serde_json::from_slice(&b).unwrap_or(json!({})))
}

fn push(repo: &str, after: &str) -> Value {
    json!({"object_kind": "push", "ref": "refs/heads/main", "after": after,
           "project": {"path_with_namespace": repo}})
}

#[tokio::test(flavor = "multi_thread")]
async fn gitlab_token_webhooks_route_once_and_never_satisfy_hmac_bindings() {
    let d = tmp("gitlab");
    let secrets = d.join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    let t = app(
        "gitlab",
        json!({"webhookSecretsDir": secrets.to_string_lossy()}),
    )
    .await;
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "gl"})))
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    std::fs::create_dir_all(secrets.join(&pid)).unwrap();
    std::fs::write(secrets.join(&pid).join("gl"), "gl-token-1\n").unwrap();
    std::fs::write(secrets.join(&pid).join("hm"), "hmac-secret\n").unwrap();
    let hooks = format!("/v1/projects/{pid}/webhooks");
    // Token mode is GitLab-only and opt-in.
    let (s, e) = t
        .as_(
            None,
            "POST",
            &hooks,
            Some(json!({"provider": "github", "repository": "acme/app", "secretRef": "gl", "auth": "gitlab-token"})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    let b = t
        .ok(
            "POST",
            &hooks,
            Some(json!({"provider": "gitlab", "repository": "acme/app", "secretRef": "gl", "auth": "gitlab-token"})),
        )
        .await;
    assert_eq!(b["auth"], "gitlab-token");
    let hb = t
        .ok(
            "POST",
            &hooks,
            Some(json!({"provider": "gitlab", "repository": "acme/signed", "secretRef": "hm"})),
        )
        .await;
    assert_eq!(hb["auth"], "hmac");

    // The right token is accepted once and routed to the bound project.
    let (s, v) = gitlab(&t, "gl-token-1", "uuid-1", &push("acme/app", "a1")).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let events = t
        .ok("GET", &format!("/v1/projects/{pid}/webhook-events"), None)
        .await;
    let ev = &events["items"].as_array().unwrap()[0];
    assert_eq!(
        (
            ev["bindingId"].clone(),
            ev["auth"].as_str(),
            ev["event"].as_str(),
            ev["delivery"].as_str()
        ),
        (
            b["id"].clone(),
            Some("gitlab-token"),
            Some("Push Hook"),
            Some("uuid-1")
        ),
        "{ev}"
    );
    // A wrong token is refused; a replayed event UUID (or the same body again) is a conflict.
    let (s, _) = gitlab(&t, "gl-token-2", "uuid-2", &push("acme/app", "a2")).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = gitlab(&t, "gl-token-1", "uuid-1", &push("acme/app", "a3")).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    let (s, v) = gitlab(&t, "gl-token-1", "uuid-4", &push("acme/app", "a1")).await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    // An HMAC binding is never satisfied by a bare token, even its own secret.
    let (s, _) = gitlab(&t, "hmac-secret", "uuid-5", &push("acme/signed", "b1")).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // A token delivery needs its event UUID.
    let r = Request::builder()
        .method("POST")
        .uri("/v1/webhooks/gitlab")
        .header("x-gitlab-token", "gl-token-1")
        .body(Body::from(push("acme/app", "c1").to_string()))
        .unwrap();
    assert_eq!(
        t.app.clone().oneshot(r).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let events = t
        .ok("GET", &format!("/v1/projects/{pid}/webhook-events"), None)
        .await;
    assert_eq!(events["items"].as_array().unwrap().len(), 1, "{events}");
}

#[tokio::test(flavor = "multi_thread")]
async fn project_lists_are_paged_filtered_and_isolated() {
    let t = team("lists", &["alice", "bob", "eve"], json!({})).await;
    let w = Some("alice");
    let (pid, mid, rid) = setup_as(
        &t,
        w,
        json!({"name": "l", "allowSelfApproval": true}),
        LOSSY,
    )
    .await;
    add_member(&t, "alice", &pid, "bob", Some("Developer")).await;
    let v = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rid})),
        )
        .await;
    let vid = v["id"].as_str().unwrap().to_string();
    let j = verify_as(&t, w, &vid).await;
    let c = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({"targets": ["python"], "allowUnverified": true})),
        )
        .await;
    t.wait_as(w, c["id"].as_str().unwrap()).await;
    for _ in 0..2 {
        t.ok_as(
            w,
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            Some(json!({"verificationJobId": j["id"], "allowUnverified": true})),
        )
        .await;
    }
    let schemas = t
        .ok_as(w, "GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let erp = &schemas["items"][0];
    let r2 = t
        .ok_as(
            w,
            "POST",
            &format!("/v1/schemas/{}/revisions", erp["id"].as_str().unwrap()),
            Some(json!({"format": "jsonschema", "text": ORDER_NO_VOID})),
        )
        .await;
    t.ok_as(
        w,
        "POST",
        &format!("/v1/projects/{pid}/drift-checks"),
        Some(json!({"fromRevisionId": erp["latestRevisionId"], "toRevisionId": r2["id"]})),
    )
    .await;

    // Jobs of the project, filtered by kind, with their staleness.
    let all = t
        .ok_as(
            Some("bob"),
            "GET",
            &format!("/v1/projects/{pid}/jobs"),
            None,
        )
        .await;
    assert_eq!(all["items"].as_array().unwrap().len(), 2, "{all}");
    let comp = t
        .ok_as(
            Some("bob"),
            "GET",
            &format!("/v1/projects/{pid}/jobs?kind=compile"),
            None,
        )
        .await;
    let comp = comp["items"].as_array().unwrap();
    assert_eq!(comp.len(), 1);
    assert_eq!(
        (comp[0]["kind"].as_str(), comp[0]["versionId"].as_str()),
        (Some("compile"), Some(vid.as_str()))
    );
    assert_eq!(
        comp[0]["stale"], true,
        "the breaking drift check invalidated it: {comp:?}"
    );
    let ver = t
        .ok_as(
            Some("bob"),
            "GET",
            &format!("/v1/projects/{pid}/jobs?kind=verification&state=succeeded"),
            None,
        )
        .await;
    assert_eq!(ver["items"][0]["id"], j["id"]);
    let (s, _) = t
        .as_(
            Some("bob"),
            "GET",
            &format!("/v1/projects/{pid}/jobs?kind=deploy"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    // Paging: one bundle per page.
    let p1 = t
        .ok_as(
            Some("bob"),
            "GET",
            &format!("/v1/mapping-versions/{vid}/bundles?limit=1"),
            None,
        )
        .await;
    assert_eq!(p1["items"].as_array().unwrap().len(), 1);
    assert!(p1["items"][0].get("manifest").is_none());
    assert_eq!(p1["items"][0]["stale"], true, "{p1}");
    let cur = p1["nextCursor"].as_str().unwrap();
    let p2 = t
        .ok_as(
            Some("bob"),
            "GET",
            &format!("/v1/mapping-versions/{vid}/bundles?limit=1&cursor={cur}"),
            None,
        )
        .await;
    assert_eq!(p2["items"].as_array().unwrap().len(), 1);
    assert!(p2["nextCursor"].is_null());
    assert_ne!(p1["items"][0]["id"], p2["items"][0]["id"]);
    let drift = t
        .ok_as(
            Some("bob"),
            "GET",
            &format!("/v1/projects/{pid}/drift-checks"),
            None,
        )
        .await;
    let d0 = &drift["items"][0];
    assert!(
        d0.get("diff").is_none() && d0["affectedMappingVersions"].is_array(),
        "{d0}"
    );
    // Webhook deliveries are for managers.
    let (s, _) = t
        .as_(
            Some("bob"),
            "GET",
            &format!("/v1/projects/{pid}/webhook-events"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    t.ok_as(
        w,
        "GET",
        &format!("/v1/projects/{pid}/webhook-events"),
        None,
    )
    .await;
    // Non-members see none of it.
    for uri in [
        format!("/v1/projects/{pid}/jobs"),
        format!("/v1/projects/{pid}/drift-checks"),
        format!("/v1/projects/{pid}/webhook-events"),
        format!("/v1/mapping-versions/{vid}/bundles"),
    ] {
        let (s, _) = t.as_(Some("eve"), "GET", &uri, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
    }
    // Another project's lists stay empty.
    let other = t
        .ok_as(
            Some("eve"),
            "POST",
            "/v1/projects",
            Some(json!({"name": "o"})),
        )
        .await;
    let oid = other["id"].as_str().unwrap();
    let jobs = t
        .ok_as(
            Some("eve"),
            "GET",
            &format!("/v1/projects/{oid}/jobs"),
            None,
        )
        .await;
    assert!(jobs["items"].as_array().unwrap().is_empty());
}
