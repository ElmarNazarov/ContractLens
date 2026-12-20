//! REST API acceptance tests: full mapping lifecycle, policies, auth and webhooks.
//!
//! The suite runs on the file store, or on PostgreSQL (a fresh schema per app) with
//! `CONTRACTLENS_TEST_BACKEND=postgres` and `CONTRACTLENS_TEST_DATABASE_URL` (CL-T-32).
mod common;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use contractlens_server::{api, auth, state};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const ORDER: &str = r#"{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}"#;
const INVOICE: &str = r#"{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}"#;
const LOSSY: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, status]\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";
const FIXED: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, {path: status, equiv: [[paid, void]]}]\nlossPolicy: {reviewer: finance}\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";

struct T {
    app: axum::Router,
    st: state::St,
    _dir: std::path::PathBuf,
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cl-api-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn app(name: &str, extra: Value) -> T {
    let t = app_idle(name, extra).await;
    contractlens_server::worker::spawn(t.st.clone());
    t
}

/// An app whose jobs stay queued until a worker is spawned explicitly.
async fn app_idle(name: &str, extra: Value) -> T {
    app_idle_in(tmp(name), extra).await
}

/// An idle app over an existing data directory.
async fn app_idle_in(d: std::path::PathBuf, extra: Value) -> T {
    let mut cfg = json!({"dataDir": d.to_string_lossy(), "workers": 2});
    if let Some(u) = common::pg_dir_url(&d).await {
        cfg["databaseUrl"] = json!(u);
    }
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    let cfg: state::Config = serde_json::from_value(cfg).unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    T {
        app: api::router(st.clone())
            .layer(axum::middleware::from_fn(contractlens_server::middleware)),
        st,
        _dir: d,
    }
}

impl T {
    async fn req(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Value, axum::http::HeaderMap) {
        let mut b = Request::builder().method(method).uri(uri);
        for (k, v) in headers {
            b = b.header(*k, *v);
        }
        let body = match body {
            Some(v) => {
                b = b.header("content-type", "application/json");
                Body::from(v.to_string())
            }
            None => Body::empty(),
        };
        let r = self
            .app
            .clone()
            .oneshot(b.body(body).unwrap())
            .await
            .unwrap();
        let status = r.status();
        let h = r.headers().clone();
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        let v = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&bytes).to_string()}));
        (status, v, h)
    }
    async fn ok(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let (s, v, _) = self.req(method, uri, body, &[]).await;
        assert!(s.is_success(), "{method} {uri}: {s} {v}");
        v
    }
    async fn wait(&self, job: &str) -> Value {
        for _ in 0..600 {
            let j = self
                .ok("GET", &format!("/v1/verification-jobs/{job}"), None)
                .await;
            if ["succeeded", "failed", "cancelled"].contains(&j["state"].as_str().unwrap()) {
                return j;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("job {job} did not finish");
    }
}

async fn setup(t: &T) -> (String, String) {
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "demo"})))
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/schemas"),
        Some(json!({"name": "erp", "format": "jsonschema", "text": ORDER})),
    )
    .await;
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/schemas"),
        Some(json!({"name": "acc", "format": "jsonschema", "text": INVOICE})),
    )
    .await;
    let m = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": LOSSY})),
        )
        .await;
    (pid, m["mapping"]["id"].as_str().unwrap().to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn lifecycle_verify_compile_bundle() {
    let t = app("life", json!({})).await;
    let (pid, mid) = setup(&t).await;
    let revs = t
        .ok("GET", &format!("/v1/mappings/{mid}/revisions"), None)
        .await;
    let rev = revs["items"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(revs["items"][0]["ok"], json!(true));
    let ver = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rev})),
        )
        .await;
    let vid = ver["id"].as_str().unwrap().to_string();
    // Re-approval returns the same immutable version.
    let again = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rev})),
        )
        .await;
    assert_eq!(again["id"], ver["id"]);

    // Compile is blocked before verification.
    let (s, v, h) = t
        .req(
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({})),
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(v["code"], "APPROVAL_REQUIRED");
    assert_eq!(h["content-type"], "application/problem+json");
    assert!(!v["requestId"].as_str().unwrap().is_empty());

    let job = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            Some(json!({"samples": 200})),
        )
        .await;
    let j = t.wait(job["id"].as_str().unwrap()).await;
    assert_eq!(j["state"], "succeeded", "{j}");
    assert_eq!(j["result"]["verdict"], "rejected");
    let obs = t
        .ok(
            "GET",
            &format!(
                "/v1/verification-jobs/{}/obligations",
                job["id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    let col = obs["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["id"] == "collision:status")
        .unwrap()
        .clone();
    assert_eq!(col["status"], "COUNTEREXAMPLE");
    let w = t
        .ok(
            "GET",
            &format!(
                "/v1/verification-jobs/{}/witnesses",
                job["id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    assert!(!w["items"].as_array().unwrap().is_empty());

    // SSE event stream replays ordered events, resumable by Last-Event-ID.
    let (s, ev, _) = t
        .req(
            "GET",
            &format!(
                "/v1/verification-jobs/{}/events",
                job["id"].as_str().unwrap()
            ),
            None,
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let raw = ev["raw"].as_str().unwrap();
    assert!(
        raw.contains("event: queued")
            && raw.contains("event: obligation")
            && raw.contains("event: succeeded")
            && raw.contains("event: end"),
        "{raw}"
    );
    let (_, ev2, _) = t
        .req(
            "GET",
            &format!(
                "/v1/verification-jobs/{}/events",
                job["id"].as_str().unwrap()
            ),
            None,
            &[("last-event-id", "2")],
        )
        .await;
    assert!(!ev2["raw"].as_str().unwrap().contains("event: queued"));

    // Fix the mapping with an approved equivalence; it verifies and compiles.
    let r2 = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": FIXED})),
        )
        .await;
    let v2 = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": r2["id"]})),
        )
        .await;
    let vid2 = v2["id"].as_str().unwrap().to_string();
    let job2 = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid2}/verification-jobs"),
            None,
        )
        .await;
    let j2 = t.wait(job2["id"].as_str().unwrap()).await;
    assert_eq!(
        j2["result"]["verdict"], "verified",
        "{}",
        j2["result"]["summary"]
    );
    let cj = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid2}/compile"),
            Some(json!({"targets": ["wasm", "python"]})),
        )
        .await;
    let c = t.wait(cj["id"].as_str().unwrap()).await;
    assert_eq!(c["state"], "succeeded", "{c}");
    let arts = t
        .ok(
            "GET",
            &format!(
                "/v1/compilation-jobs/{}/artifacts",
                cj["id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    let list = arts["artifacts"].as_array().unwrap();
    assert!(list.iter().any(|a| a["path"] == "wasm/mapping.wasm"));
    assert!(list.iter().all(|a| a["target"] != "typescript"));
    let (s, _, h) = t
        .req(
            "GET",
            &format!(
                "/v1/compilation-jobs/{}/artifacts/0",
                cj["id"].as_str().unwrap()
            ),
            None,
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert!(
        h["content-disposition"]
            .to_str()
            .unwrap()
            .starts_with("attachment")
    );

    // Fixture/differential test endpoint.
    let tr = t.ok("POST", &format!("/v1/mapping-versions/{vid2}/test"), Some(json!({"fixtures": [{"name": "paid", "input": {"id": "A", "status": "paid"}, "expect": {"ref": "A", "state": "done"}}], "samples": 50}))).await;
    assert_eq!(tr["fixturesPassed"], 1, "{tr}");

    let b = t
        .ok("POST", &format!("/v1/mapping-versions/{vid2}/bundle"), None)
        .await;
    let bv = t
        .ok(
            "POST",
            &format!("/v1/bundles/{}/verify", b["id"].as_str().unwrap()),
            Some(json!({"replay": true})),
        )
        .await;
    assert_eq!(bv["valid"], json!(true), "{bv}");
    let (s, _, h) = t
        .req(
            "GET",
            &format!("/v1/bundles/{}/download", b["id"].as_str().unwrap()),
            None,
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "application/zip");

    // Drift: a widened source enum makes the verified mapping stale.
    let schemas = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let erp = schemas["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "erp")
        .unwrap()
        .clone();
    let old = erp["latestRevisionId"].as_str().unwrap().to_string();
    let wider = ORDER.replace(r#""void"]"#, r#""void","refunded"]"#);
    let nr = t
        .ok(
            "POST",
            &format!("/v1/schemas/{}/revisions", erp["id"].as_str().unwrap()),
            Some(json!({"format": "jsonschema", "text": wider})),
        )
        .await;
    let d = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/drift-checks"),
            Some(json!({"fromRevisionId": old, "toRevisionId": nr["id"]})),
        )
        .await;
    let aff = d["affectedMappingVersions"].as_array().unwrap();
    assert!(
        aff.iter()
            .any(|a| a["mappingVersionId"] == json!(vid2) && a["status"] == "breaking"),
        "{d}"
    );
    // The drift check invalidates the linked proof: compile and bundle refuse the stale job.
    let stale = t
        .ok(
            "GET",
            &format!("/v1/verification-jobs/{}", job2["id"].as_str().unwrap()),
            None,
        )
        .await;
    assert!(stale["staleAt"].is_number(), "{stale}");
    for path in ["compile", "bundle"] {
        let (s, e, _) = t
            .req(
                "POST",
                &format!("/v1/mapping-versions/{vid2}/{path}"),
                Some(json!({})),
                &[],
            )
            .await;
        assert_eq!(
            (s, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
            "{path}: {e}"
        );
    }
    let (s, e, _) = t
        .req(
            "POST",
            &format!("/v1/mapping-versions/{vid2}/bundle"),
            Some(json!({"verificationJobId": job2["id"]})),
            &[],
        )
        .await;
    assert_eq!(e["code"], "APPROVAL_REQUIRED", "{s} {e}");

    let audit = t
        .ok("GET", &format!("/v1/projects/{pid}/audit"), None)
        .await;
    let actions: Vec<&str> = audit["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["action"].as_str().unwrap())
        .collect();
    assert!(
        actions.contains(&"mapping.approve") && actions.contains(&"bundle.export"),
        "{actions:?}"
    );

    // The rejected job carries reviewable repair suggestions, never applied automatically.
    let jobs = t
        .ok("GET", &format!("/v1/mapping-versions/{vid}/jobs"), None)
        .await;
    let rejected = jobs["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["verdict"] == "rejected")
        .expect("rejected job")
        .clone();
    let job = t
        .ok(
            "GET",
            &format!("/v1/verification-jobs/{}", rejected["id"].as_str().unwrap()),
            None,
        )
        .await;
    let reps = job["result"]["repairs"].as_array().unwrap();
    assert!(
        reps.iter()
            .any(|r| r["kind"] == "approve_equivalence" && r["weakensContract"] == json!(true)),
        "{reps:?}"
    );

    // Revoking the approval blocks new compile and bundle runs; the audit export records it.
    let (s, _, _) = t
        .req(
            "POST",
            &format!("/v1/mapping-versions/{vid2}/revoke"),
            Some(json!({"reason": ""})),
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let rv = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid2}/revoke"),
            Some(json!({"reason": "target contract changed"})),
        )
        .await;
    assert!(rv["revokedAt"].is_number(), "{rv}");
    let (s, e, _) = t
        .req(
            "POST",
            &format!("/v1/mapping-versions/{vid2}/bundle"),
            None,
            &[],
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    let (s, e, _) = t
        .req(
            "POST",
            &format!("/v1/mapping-versions/{vid2}/compile"),
            Some(json!({"targets": ["wasm"]})),
            &[],
        )
        .await;
    assert_eq!(e["code"], "APPROVAL_REQUIRED", "{s} {e}");
    let (s, raw, h) = t
        .req(
            "GET",
            &format!("/v1/projects/{pid}/audit/export"),
            None,
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(h["content-type"], "application/x-ndjson");
    let lines: Vec<Value> = raw["raw"]
        .as_str()
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(lines.iter().any(|l| l["action"] == "mapping.revoke"));
    assert!(
        lines
            .windows(2)
            .all(|w| w[0]["at"].as_i64() <= w[1]["at"].as_i64())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn idempotency_pagination_and_cancel() {
    let t = app("idem", json!({})).await;
    let k = [("idempotency-key", "abc")];
    let (s1, a, _) = t
        .req("POST", "/v1/projects", Some(json!({"name": "one"})), &k)
        .await;
    let (s2, b, _) = t
        .req("POST", "/v1/projects", Some(json!({"name": "one"})), &k)
        .await;
    assert_eq!(s1, StatusCode::CREATED);
    assert!(s2.is_success());
    assert_eq!(a["id"], b["id"]);
    let (s3, c, _) = t
        .req("POST", "/v1/projects", Some(json!({"name": "two"})), &k)
        .await;
    assert_eq!(s3, StatusCode::CONFLICT, "{c}");
    for i in 0..5 {
        t.ok(
            "POST",
            "/v1/projects",
            Some(json!({"name": format!("p{i}")})),
        )
        .await;
    }
    let p1 = t.ok("GET", "/v1/projects?limit=4", None).await;
    assert_eq!(p1["items"].as_array().unwrap().len(), 4);
    let cur = p1["nextCursor"].as_str().unwrap();
    let p2 = t
        .ok("GET", &format!("/v1/projects?limit=4&cursor={cur}"), None)
        .await;
    assert_eq!(p2["items"].as_array().unwrap().len(), 2);
    assert!(p2["nextCursor"].is_null());
    let (s, v, _) = t.req("GET", "/v1/projects?cursor=!!", None, &[]).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");

    // Unknown fields are rejected; unknown ids are 404.
    let (s, _, _) = t
        .req(
            "POST",
            "/v1/projects",
            Some(json!({"name": "x", "evil": 1})),
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, _, _) = t
        .req("GET", "/v1/projects/prj_doesnotexist", None, &[])
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _, _) = t.req("GET", "/v1/projects/..%2f..%2fetc", None, &[]).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    // A queued or running job can be cancelled; cancel is idempotent.
    let (_, mid) = setup(&t).await;
    let revs = t
        .ok("GET", &format!("/v1/mappings/{mid}/revisions"), None)
        .await;
    let ver = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": revs["items"][0]["id"]})),
        )
        .await;
    let job = t
        .ok(
            "POST",
            &format!(
                "/v1/mapping-versions/{}/verification-jobs",
                ver["id"].as_str().unwrap()
            ),
            None,
        )
        .await;
    let jid = job["id"].as_str().unwrap();
    t.ok("POST", &format!("/v1/verification-jobs/{jid}/cancel"), None)
        .await;
    let j = t.wait(jid).await;
    assert!(
        j["state"] == "cancelled" || j["state"] == "succeeded",
        "{j}"
    );
    t.ok("POST", &format!("/v1/verification-jobs/{jid}/cancel"), None)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn team_mode_auth_roles_and_isolation() {
    let tokens = json!({"tokens": [
        {"sha256": auth::token_hash("alice-token"), "principal": "alice"},
        {"sha256": auth::token_hash("bob-token"), "principal": "bob"},
        {"sha256": auth::token_hash("ops-token"), "principal": "ops", "operator": true}
    ]});
    let t = app("team", json!({"mode": "team", "auth": tokens})).await;
    let alice = [("authorization", "Bearer alice-token")];
    let bob = [("authorization", "Bearer bob-token")];
    let (s, _, _) = t.req("GET", "/v1/projects", None, &[]).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _, _) = t
        .req(
            "GET",
            "/v1/projects",
            None,
            &[("authorization", "Bearer wrong")],
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (_, p, _) = t
        .req(
            "POST",
            "/v1/projects",
            Some(json!({"name": "secret"})),
            &alice,
        )
        .await;
    let pid = p["id"].as_str().unwrap();
    // Bob is not a member: indistinguishable from a missing project.
    let (s, _, _) = t
        .req("GET", &format!("/v1/projects/{pid}"), None, &bob)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (_, l, _) = t.req("GET", "/v1/projects", None, &bob).await;
    assert!(l["items"].as_array().unwrap().is_empty());
    // Operators see pools but not project data.
    let (s, _, _) = t
        .req(
            "GET",
            "/v1/worker-pools",
            None,
            &[("authorization", "Bearer ops-token")],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = t.req("GET", "/v1/worker-pools", None, &bob).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Bob becomes a Developer: can write, cannot approve or manage.
    let (s, _, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/members"),
            Some(json!({"principal": "bob", "role": "Developer"})),
            &alice,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": "erp", "format": "jsonschema", "text": ORDER})),
            &bob,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": "acc", "format": "jsonschema", "text": INVOICE})),
            &bob,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (_, m, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": LOSSY})),
            &bob,
        )
        .await;
    let mid = m["mapping"]["id"].as_str().unwrap();
    let rid = m["revision"]["id"].as_str().unwrap();
    let (s, v, _) = t
        .req(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rid})),
            &bob,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    let (s, _, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/members"),
            Some(json!({"principal": "eve", "role": "Owner"})),
            &bob,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Alice (Owner) approves Bob's revision: separation of duties holds.
    let (s, _, _) = t
        .req(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rid})),
            &alice,
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    // Model suggestions are off by default.
    let (s, v, _) = t
        .req(
            "POST",
            &format!("/v1/mappings/{mid}/suggestions"),
            Some(json!({"source": "erp#Order", "target": "acc#Invoice", "useModel": true})),
            &bob,
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    let (s, v, _) = t
        .req(
            "POST",
            &format!("/v1/mappings/{mid}/suggestions"),
            Some(json!({"source": "erp#Order", "target": "acc#Invoice"})),
            &bob,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["origin"], "deterministic");
}

#[tokio::test(flavor = "multi_thread")]
async fn personal_mode_refuses_non_loopback_and_webhooks_are_signed() {
    let d = tmp("bind");
    let cfg: state::Config =
        serde_json::from_value(json!({"dataDir": d.to_string_lossy(), "bind": "0.0.0.0:8080"}))
            .unwrap();
    assert!(state::AppState::new(cfg).await.is_err());

    let secret = d.join("whsecret");
    std::fs::write(&secret, "s3cret").unwrap();
    let t = app(
        "hook",
        json!({"webhookSecretFile": secret.to_string_lossy()}),
    )
    .await;
    use hmac::{KeyInit, Mac};
    let body = r#"{"ref":"refs/heads/main","repository":{"full_name":"acme/app"}}"#;
    let ts = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs())
    .to_string();
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(b"s3cret").unwrap();
    mac.update(format!("{ts}.{body}").as_bytes());
    let sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    let send = |sig: String, ts: String, delivery: &'static str| {
        let app = t.app.clone();
        async move {
            let r = Request::builder()
                .method("POST")
                .uri("/v1/webhooks/github")
                .header("x-contractlens-signature", sig)
                .header("x-contractlens-timestamp", ts)
                .header("x-contractlens-delivery", delivery)
                .body(Body::from(body))
                .unwrap();
            app.oneshot(r).await.unwrap().status()
        }
    };
    assert_eq!(
        send(sig.clone(), ts.clone(), "d1").await,
        StatusCode::ACCEPTED
    );
    assert_eq!(
        send(sig.clone(), ts.clone(), "d1").await,
        StatusCode::CONFLICT,
        "replay"
    );
    assert_eq!(
        send("sha256=00".into(), ts.clone(), "d2").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        send(sig, "1000".into(), "d3").await,
        StatusCode::FORBIDDEN,
        "stale"
    );
}

/// Runs only when `CONTRACTLENS_TEST_DATABASE_URL` points at a PostgreSQL instance.
#[tokio::test(flavor = "multi_thread")]
async fn postgres_backend_lifecycle() {
    let Ok(url) = std::env::var("CONTRACTLENS_TEST_DATABASE_URL") else {
        eprintln!("skipped: CONTRACTLENS_TEST_DATABASE_URL not set");
        return;
    };
    let t = app("pg", json!({"databaseUrl": url})).await;
    let (_, mid) = setup(&t).await;
    let revs = t
        .ok("GET", &format!("/v1/mappings/{mid}/revisions"), None)
        .await;
    let ver = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": revs["items"][0]["id"]})),
        )
        .await;
    let k = [("idempotency-key", "pg-1")];
    let uri = format!(
        "/v1/mapping-versions/{}/verification-jobs",
        ver["id"].as_str().unwrap()
    );
    let (_, a, _) = t.req("POST", &uri, None, &k).await;
    let (_, b, _) = t.req("POST", &uri, None, &k).await;
    assert_eq!(a["id"], b["id"]);
    let j = t.wait(a["id"].as_str().unwrap()).await;
    assert_eq!(j["result"]["verdict"], "rejected", "{j}");
    let (_, ev, _) = t
        .req(
            "GET",
            &format!("/v1/verification-jobs/{}/events", a["id"].as_str().unwrap()),
            None,
            &[],
        )
        .await;
    assert!(ev["raw"].as_str().unwrap().contains("event: succeeded"));

    // Documents keep their exact JSON text (number spelling, NUL) so digests survive a reload.
    let db = &t.st.db;
    let raw = r#"{"id":"cmp_0000000000000000000001","projectId":"p","x":5.0E-1,"z":-0.0,"big":123456789012345678901234567890.5,"s":"a\u0000b"}"#;
    let doc: Value = serde_json::from_str(raw).unwrap();
    db.put("composition", "cmp_0000000000000000000001", "p", &doc)
        .await
        .unwrap();
    let back = db
        .get("composition", "cmp_0000000000000000000001")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        contractlens_core::value::canonical_json(&back),
        contractlens_core::value::canonical_json(&doc)
    );
    assert_eq!(back.to_string(), doc.to_string());

    // Concurrent appends to one job's event log get distinct, gap-free sequence numbers.
    let jid = contractlens_server::db::new_id("job");
    let mut tasks = vec![];
    for i in 0..32 {
        let db = db.clone();
        let jid = jid.clone();
        tasks.push(tokio::spawn(async move {
            db.append_event(&jid, json!({"type": "obligation", "i": i}))
                .await
        }));
    }
    let mut seqs = vec![];
    for t in tasks {
        seqs.push(t.await.unwrap().expect("append_event"));
    }
    seqs.sort();
    assert_eq!(seqs, (1..=32).collect::<Vec<u64>>());
}

// ------------------------------------------------------------------ regression tests

/// Approve the first revision of a mapping and return the mapping version id.
async fn approve_first(t: &T, mid: &str) -> String {
    let revs = t
        .ok("GET", &format!("/v1/mappings/{mid}/revisions"), None)
        .await;
    let ver = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": revs["items"][0]["id"]})),
        )
        .await;
    ver["id"].as_str().unwrap().to_string()
}

fn team_tokens(names: &[&str]) -> Value {
    json!({"tokens": names.iter().map(|n| json!({"sha256": auth::token_hash(&format!("{n}-token")), "principal": n})).collect::<Vec<_>>()})
}

fn bearer(n: &str) -> String {
    format!("Bearer {n}-token")
}

#[tokio::test(flavor = "multi_thread")]
async fn only_owners_manage_owners_and_admins() {
    let t = app_idle(
        "owners",
        json!({"mode": "team", "auth": team_tokens(&["alice", "bob", "carol"])}),
    )
    .await;
    let (alice, bob) = (bearer("alice"), bearer("bob"));
    let a = [("authorization", alice.as_str())];
    let b = [("authorization", bob.as_str())];
    let (_, p, _) = t
        .req("POST", "/v1/projects", Some(json!({"name": "p"})), &a)
        .await;
    let pid = p["id"].as_str().unwrap();
    let members = format!("/v1/projects/{pid}/members");
    let set =
        |who: &'static str, role: Option<&'static str>| json!({"principal": who, "role": role});
    let (s, _, _) = t
        .req("POST", &members, Some(set("bob", Some("Admin"))), &a)
        .await;
    assert_eq!(s, StatusCode::OK);
    // An Admin cannot demote or remove an Owner, promote itself or grant Admin.
    for body in [
        set("alice", Some("Operator")),
        set("alice", None),
        set("bob", Some("Owner")),
        set("carol", Some("Admin")),
    ] {
        let (s, v, _) = t.req("POST", &members, Some(body.clone()), &b).await;
        assert_eq!(s, StatusCode::FORBIDDEN, "{body} {v}");
    }
    let (s, _, _) = t.req("GET", &format!("/v1/projects/{pid}"), None, &a).await;
    assert_eq!(s, StatusCode::OK, "alice keeps access");
    // An Admin may still manage non-manager roles.
    let (s, _, _) = t
        .req("POST", &members, Some(set("carol", Some("Developer"))), &b)
        .await;
    assert_eq!(s, StatusCode::OK);
    // The last Owner cannot step down.
    let (s, v, _) = t
        .req("POST", &members, Some(set("alice", Some("Developer"))), &a)
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    // With a second Owner, she can.
    let (s, _, _) = t
        .req("POST", &members, Some(set("bob", Some("Owner"))), &a)
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v, _) = t
        .req("POST", &members, Some(set("alice", Some("Developer"))), &a)
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_creation_does_not_burn_the_idempotency_key() {
    let t = app_idle("idemfail", json!({"maxQueuedJobsPerProject": 1})).await;
    let (_, mid) = setup(&t).await;
    let vid = approve_first(&t, &mid).await;
    let uri = format!("/v1/mapping-versions/{vid}/verification-jobs");
    let first = t.ok("POST", &uri, Some(json!({}))).await;
    let k = [("idempotency-key", "k1")];
    let (s, v, _) = t.req("POST", &uri, Some(json!({})), &k).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{v}");
    t.ok(
        "POST",
        &format!(
            "/v1/verification-jobs/{}/cancel",
            first["id"].as_str().unwrap()
        ),
        None,
    )
    .await;
    let (s, a, _) = t.req("POST", &uri, Some(json!({})), &k).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{a}");
    let (s, b, _) = t.req("POST", &uri, Some(json!({})), &k).await;
    assert!(s.is_success(), "{b}");
    assert_eq!(a["id"], b["id"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn project_replay_requires_membership() {
    let t = app_idle(
        "projreplay",
        json!({"mode": "team", "auth": team_tokens(&["alice", "bob"])}),
    )
    .await;
    let (alice, bob) = (bearer("alice"), bearer("bob"));
    let ak = [("authorization", alice.as_str()), ("idempotency-key", "k")];
    let b = [("authorization", bob.as_str())];
    let (_, p, _) = t
        .req("POST", "/v1/projects", Some(json!({"name": "p"})), &ak)
        .await;
    let pid = p["id"].as_str().unwrap();
    let members = format!("/v1/projects/{pid}/members");
    t.req(
        "POST",
        &members,
        Some(json!({"principal": "bob", "role": "Owner"})),
        &ak[..1],
    )
    .await;
    let (s, _, _) = t
        .req(
            "POST",
            &members,
            Some(json!({"principal": "alice", "role": null})),
            &b,
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, v, _) = t
        .req("POST", "/v1/projects", Some(json!({"name": "p"})), &ak)
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn compositions_are_idempotent_and_refuse_revoked_stages() {
    let t = app_idle("compose", json!({})).await;
    let (pid, mid) = setup(&t).await;
    let vid = approve_first(&t, &mid).await;
    let uri = format!("/v1/projects/{pid}/compositions");
    let body = json!({"name": "c", "stages": [vid, vid]});
    let k = [("idempotency-key", "ck")];
    let (s1, a, _) = t.req("POST", &uri, Some(body.clone()), &k).await;
    let (s2, b, _) = t.req("POST", &uri, Some(body.clone()), &k).await;
    assert_eq!(s1, StatusCode::CREATED, "{a}");
    assert!(s2.is_success(), "{b}");
    assert_eq!(a["composition"]["id"], b["composition"]["id"]);
    assert_eq!(a["job"]["id"], b["job"]["id"]);
    assert_eq!(a["job"]["input"]["compositionId"], a["composition"]["id"]);
    let list = t.ok("GET", &uri, None).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    t.ok(
        "POST",
        &format!("/v1/mapping-versions/{vid}/revoke"),
        Some(json!({"reason": "wrong"})),
    )
    .await;
    let (s, e, _) = t.req("POST", &uri, Some(body), &[]).await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn operators_cancel_without_reading_payloads() {
    let t = app(
        "opcancel",
        json!({"mode": "team", "auth": team_tokens(&["alice", "ops"])}),
    )
    .await;
    let (alice, ops) = (bearer("alice"), bearer("ops"));
    let a = [("authorization", alice.as_str())];
    let o = [("authorization", ops.as_str())];
    let (_, p, _) = t
        .req(
            "POST",
            "/v1/projects",
            Some(json!({"name": "p", "allowSelfApproval": true})),
            &a,
        )
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    t.req(
        "POST",
        &format!("/v1/projects/{pid}/members"),
        Some(json!({"principal": "ops", "role": "Operator"})),
        &a,
    )
    .await;
    for (n, text) in [("erp", ORDER), ("acc", INVOICE)] {
        t.req(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": n, "format": "jsonschema", "text": text})),
            &a,
        )
        .await;
    }
    let (_, m, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": LOSSY})),
            &a,
        )
        .await;
    let (_, v, _) = t
        .req(
            "POST",
            &format!(
                "/v1/mappings/{}/approve",
                m["mapping"]["id"].as_str().unwrap()
            ),
            Some(json!({"revisionId": m["revision"]["id"]})),
            &a,
        )
        .await;
    let (_, job, _) = t
        .req(
            "POST",
            &format!(
                "/v1/mapping-versions/{}/verification-jobs",
                v["id"].as_str().unwrap()
            ),
            Some(json!({"samples": 50})),
            &a,
        )
        .await;
    let jid = job["id"].as_str().unwrap();
    for _ in 0..600 {
        let (_, j, _) = t
            .req("GET", &format!("/v1/verification-jobs/{jid}"), None, &a)
            .await;
        if j["state"] == "succeeded" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let (s, _, _) = t
        .req("GET", &format!("/v1/verification-jobs/{jid}"), None, &o)
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, c, _) = t
        .req(
            "POST",
            &format!("/v1/verification-jobs/{jid}/cancel"),
            None,
            &o,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{c}");
    assert_eq!(c["state"], "succeeded");
    for k in ["input", "result", "error"] {
        assert!(c.get(k).is_none(), "operator view leaks {k}: {c}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn personal_mode_rejects_foreign_hosts_origins_and_simple_bodies() {
    let t = app_idle("csrf", json!({})).await;
    let post = |headers: Vec<(&'static str, &'static str)>, body: &'static str| {
        let app = t.app.clone();
        async move {
            let mut b = Request::builder().method("POST").uri("/v1/projects");
            for (k, v) in headers {
                b = b.header(k, v);
            }
            app.oneshot(b.body(Body::from(body)).unwrap())
                .await
                .unwrap()
                .status()
        }
    };
    let json_ct = ("content-type", "application/json");
    let body = r#"{"name":"x"}"#;
    assert_eq!(
        post(vec![("content-type", "text/plain")], body).await,
        StatusCode::UNSUPPORTED_MEDIA_TYPE
    );
    assert_eq!(
        post(vec![json_ct, ("host", "evil.example")], body).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(vec![json_ct, ("origin", "http://evil.example")], body).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        post(
            vec![
                json_ct,
                ("host", "127.0.0.1:8080"),
                ("origin", "http://localhost:3000")
            ],
            body
        )
        .await,
        StatusCode::CREATED
    );
    let (s, _, _) = t
        .req(
            "GET",
            "/v1/projects",
            None,
            &[("host", "rebind.evil.example:8080")],
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = t
        .req("GET", "/v1/projects", None, &[("host", "[::1]:8080")])
        .await;
    assert_eq!(s, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn client_profiles_are_bounded_and_weak_proofs_do_not_open_the_gate() {
    let t = app("profile", json!({})).await;
    let (_, mid) = setup(&t).await;
    let r2 = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/revisions"),
            Some(json!({"text": FIXED})),
        )
        .await;
    let v = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": r2["id"]})),
        )
        .await;
    let vid = v["id"].as_str().unwrap();
    let uri = format!("/v1/mapping-versions/{vid}/verification-jobs");
    let huge = json!({"profile": {"maxVectorItems": 4_000_000_000u64, "timeoutMs": 1_000_000_000_000u64, "memoryMb": 1024, "maxObligations": 100, "totalBudgetMs": 1_800_000}});
    let (s, e, _) = t.req("POST", &uri, Some(huge), &[]).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    let weak = json!({"profile": {"maxVectorItems": 0, "timeoutMs": 60_000, "memoryMb": 1024, "maxObligations": 100, "totalBudgetMs": 1_800_000}, "samples": 50});
    let job = t.ok("POST", &uri, Some(weak)).await;
    let j = t.wait(job["id"].as_str().unwrap()).await;
    assert_eq!(j["result"]["verdict"], "verified", "{j}");
    let (s, e, _) = t
        .req(
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(json!({})),
            &[],
        )
        .await;
    assert_eq!(
        (s, e["code"].as_str()),
        (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
        "{e}"
    );
    let (s, e, _) = t
        .req(
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            None,
            &[],
        )
        .await;
    assert_eq!(e["code"], "APPROVAL_REQUIRED", "{s} {e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn webhook_replays_with_a_new_delivery_id_are_rejected() {
    let d = tmp("hook2");
    let secret = d.join("whsecret");
    std::fs::write(&secret, "s3cret").unwrap();
    let t = app_idle(
        "hook2",
        json!({"webhookSecretFile": secret.to_string_lossy()}),
    )
    .await;
    use hmac::{KeyInit, Mac};
    let body = r#"{"ref":"refs/heads/main","repository":{"full_name":"acme/app"}}"#;
    let ts = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs())
    .to_string();
    let sign = |m: &str| {
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(b"s3cret").unwrap();
        mac.update(m.as_bytes());
        format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
    };
    let send = |provider: &'static str, h: Vec<(&'static str, String)>| {
        let app = t.app.clone();
        async move {
            let mut r = Request::builder()
                .method("POST")
                .uri(format!("/v1/webhooks/{provider}"));
            for (k, v) in h {
                r = r.header(k, v);
            }
            app.oneshot(r.body(Body::from(body)).unwrap())
                .await
                .unwrap()
                .status()
        }
    };
    let native = sign(&format!("{ts}.{body}"));
    let cl = |delivery: &str| {
        vec![
            ("x-contractlens-signature", native.clone()),
            ("x-contractlens-timestamp", ts.clone()),
            ("x-contractlens-delivery", delivery.to_string()),
        ]
    };
    assert_eq!(send("github", cl("d1")).await, StatusCode::ACCEPTED);
    assert_eq!(send("github", cl("d2")).await, StatusCode::CONFLICT);
    assert_eq!(send("gitlab", cl("d3")).await, StatusCode::CONFLICT);
    let gh = sign(body);
    let hub = |delivery: &str| {
        vec![
            ("x-hub-signature-256", gh.clone()),
            ("x-github-delivery", delivery.to_string()),
        ]
    };
    assert_eq!(send("github", hub("g1")).await, StatusCode::ACCEPTED);
    assert_eq!(send("github", hub("g2")).await, StatusCode::CONFLICT);
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_jobs_of_revoked_versions_do_not_run() {
    let t = app_idle("revokequeued", json!({})).await;
    let (_, mid) = setup(&t).await;
    let vid = approve_first(&t, &mid).await;
    let job = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            Some(json!({"samples": 50})),
        )
        .await;
    t.ok(
        "POST",
        &format!("/v1/mapping-versions/{vid}/revoke"),
        Some(json!({"reason": "wrong"})),
    )
    .await;
    contractlens_server::worker::spawn(t.st.clone());
    let j = t.wait(job["id"].as_str().unwrap()).await;
    assert_eq!(j["state"], "failed", "{j}");
    assert_eq!(j["error"]["code"], "APPROVAL_REQUIRED", "{j}");
}

#[tokio::test(flavor = "multi_thread")]
async fn model_suggestions_authenticate_to_the_ai_worker() {
    use axum::routing::post;
    let fake = axum::Router::new()
        // The API checks the provider's locality before sending anything (consent `true` = local).
        .route(
            "/health",
            axum::routing::get(|| async {
                axum::Json(json!({"status": "ok", "locality": "local"}))
            }),
        )
        .route(
            "/v1/suggest",
            post(|h: axum::http::HeaderMap| async move {
                if h.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer ai-secret")
                {
                    return (StatusCode::UNAUTHORIZED, axum::Json(json!({}))).into_response();
                }
                axum::Json(json!({"draft": LOSSY, "provider": "fake", "redactions": 0}))
                    .into_response()
            }),
        );
    use axum::response::IntoResponse;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    let d = tmp("aitok");
    let tok = d.join("ai.token");
    std::fs::write(&tok, "ai-secret\n").unwrap();
    let t = app_idle(
        "ai",
        json!({"aiWorkerUrl": format!("http://{addr}"), "aiWorkerTokenFile": tok.to_string_lossy()}),
    )
    .await;
    let p = t
        .ok(
            "POST",
            "/v1/projects",
            Some(json!({"name": "ai", "aiConsent": true})),
        )
        .await;
    let pid = p["id"].as_str().unwrap();
    for (n, text) in [("erp", ORDER), ("acc", INVOICE)] {
        t.ok(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": n, "format": "jsonschema", "text": text})),
        )
        .await;
    }
    let m = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": LOSSY})),
        )
        .await;
    let v = t
        .ok(
            "POST",
            &format!(
                "/v1/mappings/{}/suggestions",
                m["mapping"]["id"].as_str().unwrap()
            ),
            Some(json!({"source": "erp#Order", "target": "acc#Invoice", "useModel": true})),
        )
        .await;
    assert_eq!(v["origin"], "model", "{v}");
    assert_eq!(v["typeCheck"]["ok"], json!(true), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sse_delivers_the_terminal_event_written_after_the_state() {
    let t = app_idle("sse", json!({})).await;
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "sse"})))
        .await;
    let pid = p["id"].as_str().unwrap();
    let jid = contractlens_server::db::new_id("job");
    let doc = json!({"id": jid, "projectId": pid, "kind": "verification", "state": "succeeded", "input": {}, "result": null});
    t.st.db.put("job", &jid, pid, &doc).await.unwrap();
    t.st.db
        .append_event(&jid, json!({"type": "started"}))
        .await
        .unwrap();
    let st = t.st.clone();
    let j2 = jid.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        st.db
            .append_event(&j2, json!({"type": "succeeded"}))
            .await
            .unwrap();
    });
    let (_, ev, _) = t
        .req(
            "GET",
            &format!("/v1/verification-jobs/{jid}/events"),
            None,
            &[("last-event-id", "1")],
        )
        .await;
    let raw = ev["raw"].as_str().unwrap();
    assert!(
        raw.contains("event: succeeded") && raw.contains("event: end"),
        "{raw}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_lost_its_lease_cannot_finish_the_job() {
    let t = app_idle("lease", json!({})).await;
    let (_, mid) = setup(&t).await;
    let vid = approve_first(&t, &mid).await;
    let job = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            None,
        )
        .await;
    let jid = job["id"].as_str().unwrap();
    // Worker A claims the job with a lease that has already lapsed; worker B reclaims it.
    let a = t.st.db.claim_job("worker-a", 0).await.unwrap().unwrap();
    assert_eq!(a["id"], json!(jid));
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    let b =
        t.st.db
            .claim_job("worker-b", 120_000)
            .await
            .unwrap()
            .unwrap();
    assert_eq!(b["lease"]["owner"], "worker-b");
    let done = contractlens_server::worker::finish(
        &t.st,
        jid,
        "worker-a",
        "succeeded",
        json!({"verdict": "verified"}),
        Value::Null,
    )
    .await;
    assert!(!done, "a stale worker must not commit");
    let j = t.st.db.get("job", jid).await.unwrap().unwrap();
    assert_eq!(j["state"], "running");
    assert_eq!(j["lease"]["owner"], "worker-b");
    assert!(j["result"].is_null(), "{j}");
    assert!(
        contractlens_server::worker::finish(
            &t.st,
            jid,
            "worker-b",
            "failed",
            Value::Null,
            json!({"code": "X"})
        )
        .await
    );
    let (_, ev, _) = t
        .req(
            "GET",
            &format!("/v1/verification-jobs/{jid}/events"),
            None,
            &[],
        )
        .await;
    let raw = ev["raw"].as_str().unwrap();
    assert!(
        !raw.contains("event: succeeded") && raw.contains("event: failed"),
        "{raw}"
    );
}

/// Jobs of one mapping version (all states).
async fn version_jobs(t: &T, vid: &str) -> Vec<Value> {
    let v = t
        .ok("GET", &format!("/v1/mapping-versions/{vid}/jobs"), None)
        .await;
    v["items"].as_array().unwrap().clone()
}

/// A 409 for a request whose key is still reserved by an in-flight request.
fn assert_in_progress(s: StatusCode, v: &Value, h: &axum::http::HeaderMap) {
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    assert_eq!(v["code"], "CONFLICT", "{v}");
    let after: u64 = h
        .get("retry-after")
        .and_then(|x| x.to_str().ok())
        .and_then(|x| x.parse().ok())
        .expect("Retry-After");
    assert!((1..=60).contains(&after), "{after}");
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_retries_with_one_idempotency_key_create_one_object() {
    let t = app_idle("idemrace", json!({})).await;
    let (pid, mid) = setup(&t).await;
    let vid = approve_first(&t, &mid).await;
    for (uri, body) in [
        (
            format!("/v1/projects/{pid}/compositions"),
            json!({"name": "c", "stages": [vid, vid]}),
        ),
        (
            format!("/v1/mapping-versions/{vid}/verification-jobs"),
            json!({}),
        ),
    ] {
        let tasks: Vec<_> = (0..16)
            .map(|_| {
                let app = t.app.clone();
                let (uri, body) = (uri.clone(), body.to_string());
                tokio::spawn(async move {
                    let r = Request::builder()
                        .method("POST")
                        .uri(uri)
                        .header("content-type", "application/json")
                        .header("idempotency-key", "race")
                        .body(Body::from(body))
                        .unwrap();
                    let r = app.oneshot(r).await.unwrap();
                    let (s, h) = (r.status(), r.headers().clone());
                    let b = r.into_body().collect().await.unwrap().to_bytes();
                    (s, serde_json::from_slice::<Value>(&b).unwrap(), h)
                })
            })
            .collect();
        let mut ids = std::collections::BTreeSet::new();
        for task in tasks {
            let (s, v, h) = task.await.unwrap();
            if s.is_success() {
                let id = if v["composition"].is_object() {
                    &v["composition"]["id"]
                } else {
                    &v["id"]
                };
                ids.insert(id.as_str().unwrap().to_string());
            } else {
                assert_in_progress(s, &v, &h);
            }
        }
        assert_eq!(ids.len(), 1, "{uri}: {ids:?}");
    }
    let list = t
        .ok("GET", &format!("/v1/projects/{pid}/compositions"), None)
        .await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    // One composition job and one verification job.
    assert_eq!(version_jobs(&t, &vid).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn in_flight_idempotency_reservations_are_not_taken_over() {
    let t = app_idle("idemflight", json!({})).await;
    let (_, mid) = setup(&t).await;
    let vid = approve_first(&t, &mid).await;
    let uri = format!("/v1/mapping-versions/{vid}/verification-jobs");
    let scope = format!("local|verify:{vid}|k");
    let hash = contractlens_core::digest::sha256(b"");
    // Another request reserved the key just now and has not stored its job yet.
    assert_eq!(
        t.st.db
            .idempotency(&scope, &hash, "job_000000000000inflight")
            .await
            .unwrap(),
        Ok(None)
    );
    let k = [("idempotency-key", "k")];
    let (s, v, h) = t.req("POST", &uri, None, &k).await;
    assert_in_progress(s, &v, &h);
    assert!(version_jobs(&t, &vid).await.is_empty());
    // The first request then fails and releases the key: a retry creates the job once.
    t.st.db
        .idempotency_release(&scope, "job_000000000000inflight")
        .await
        .unwrap();
    let (s, a, _) = t.req("POST", &uri, None, &k).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{a}");
    let (s, b, _) = t.req("POST", &uri, None, &k).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    assert_eq!(a["id"], b["id"]);
    assert_eq!(version_jobs(&t, &vid).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn stale_idempotency_reservations_are_taken_over() {
    let d = tmp("idemstale");
    let t = app_idle_in(d.clone(), json!({})).await;
    let (_, mid) = setup(&t).await;
    let vid = approve_first(&t, &mid).await;
    let uri = format!("/v1/mapping-versions/{vid}/verification-jobs");
    // A reservation left behind two minutes ago by a server that stopped before storing.
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        - 120_000;
    let scope = format!("local|verify:{vid}|k");
    let hash = contractlens_core::digest::sha256(b"");
    #[cfg(feature = "postgres")]
    if let contractlens_server::db::Db::Pg(p) = &t.st.db {
        sqlx::query("INSERT INTO cl_idempotency (scope, hash, ref, created_at) VALUES ($1, $2, 'job_000000000000dangling', now() - interval '2 minutes')")
            .bind(&scope)
            .bind(&hash)
            .execute(p.pool())
            .await
            .unwrap();
    }
    if !common::pg_suite() {
        std::fs::write(
            d.join("meta/idempotency.json"),
            json!({scope: [hash, "job_000000000000dangling", at]}).to_string(),
        )
        .unwrap();
    }
    drop(t);
    let t = app_idle_in(d, json!({})).await;
    let k = [("idempotency-key", "k")];
    let (s, a, _) = t.req("POST", &uri, None, &k).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{a}");
    let (s, b, _) = t.req("POST", &uri, None, &k).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{b}");
    assert_eq!(a["id"], b["id"]);
    assert_eq!(version_jobs(&t, &vid).await.len(), 1);
}

/// A GitHub-style delivery (`X-Hub-Signature-256` over the body).
async fn hub_delivery(
    t: &T,
    provider: &str,
    secret: &[u8],
    delivery: &str,
    body: &Value,
) -> (StatusCode, Value) {
    use hmac::{KeyInit, Mac};
    let body = body.to_string();
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret).unwrap();
    mac.update(body.as_bytes());
    let sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    let r = Request::builder()
        .method("POST")
        .uri(format!("/v1/webhooks/{provider}"))
        .header("x-hub-signature-256", sig)
        .header("x-github-delivery", delivery)
        .header("x-github-event", "push")
        .body(Body::from(body))
        .unwrap();
    let r = t.app.clone().oneshot(r).await.unwrap();
    let s = r.status();
    let b = r.into_body().collect().await.unwrap().to_bytes();
    (
        s,
        serde_json::from_slice(&b).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&b)})),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn webhooks_are_scoped_to_the_bound_project() {
    let d = tmp("hookscope");
    let secrets = d.join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    let t = app(
        "hookscope",
        json!({"webhookSecretsDir": secrets.to_string_lossy()}),
    )
    .await;
    let (pid, mid) = setup(&t).await;
    // Secrets live in the project's own subdirectory.
    std::fs::create_dir_all(secrets.join(&pid)).unwrap();
    std::fs::write(secrets.join(&pid).join("acme-app"), "p1secret\n").unwrap();
    let vid = approve_first(&t, &mid).await;
    let other = t
        .ok("POST", "/v1/projects", Some(json!({"name": "other"})))
        .await;
    let oid = other["id"].as_str().unwrap();
    // Another project cannot reference (or probe) a secret provisioned for this one.
    let (s, v, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{oid}/webhooks"),
            Some(
                json!({"provider": "github", "repository": "acme/other", "secretRef": "acme-app"}),
            ),
            &[],
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    let hooks = format!("/v1/projects/{pid}/webhooks");
    let bind = |repo: &str, secret: &str| json!({"provider": "github", "repository": repo, "secretRef": secret});
    for bad in [
        bind("acme/app", "../acme-app"),
        bind("acme/app", "missing"),
        bind("", "acme-app"),
    ] {
        let (s, v, _) = t.req("POST", &hooks, Some(bad), &[]).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
    }
    let (s, b, _) = t
        .req("POST", &hooks, Some(bind("acme/app", "acme-app")), &[])
        .await;
    assert_eq!(s, StatusCode::CREATED, "{b}");
    assert_eq!(b["projectId"], json!(pid));
    assert!(b.get("secret").is_none(), "{b}");
    let (s, v, _) = t
        .req("POST", &hooks, Some(bind("acme/app", "acme-app")), &[])
        .await;
    assert_eq!(s, StatusCode::CONFLICT, "{v}");
    let list = t.ok("GET", &hooks, None).await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");

    // Routed by repository to the bound project, verified with that binding's secret.
    let push = json!({"ref": "refs/heads/main", "repository": {"full_name": "acme/app"}});
    let (s, v) = hub_delivery(&t, "github", b"p1secret", "g1", &push).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let events =
        t.st.db
            .list("webhook_event", Some(&pid), None, 100)
            .await
            .unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["bindingId"], b["id"]);
    for p in [oid, "_webhooks"] {
        assert!(
            t.st.db
                .list("webhook_event", Some(p), None, 100)
                .await
                .unwrap()
                .is_empty()
        );
    }
    // Another secret, an unbound repository, another provider: refused alike (which
    // repositories are bound is not revealed).
    let push2 = json!({"ref": "refs/heads/dev", "repository": {"full_name": "acme/app"}});
    let (s, _) = hub_delivery(&t, "github", b"other", "g2", &push2).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let unbound = json!({"repository": {"full_name": "acme/other"}});
    let (s, _) = hub_delivery(&t, "github", b"p1secret", "g3", &unbound).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = hub_delivery(&t, "gitlab", b"p1secret", "g4", &push2).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // Replay protections still hold.
    let (s, _) = hub_delivery(&t, "github", b"p1secret", "g5", &push).await;
    assert_eq!(s, StatusCode::CONFLICT);

    // A reported schema change enqueues a drift check in the bound project.
    let schemas = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let erp = schemas["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "erp")
        .unwrap()
        .clone();
    let from = erp["latestRevisionId"].as_str().unwrap().to_string();
    let changed = ORDER.replace(r#""void"]"#, r#""void","refunded"]"#);
    let rev = t
        .ok(
            "POST",
            &format!("/v1/schemas/{}/revisions", erp["id"].as_str().unwrap()),
            Some(json!({"name": "erp", "format": "jsonschema", "text": changed})),
        )
        .await;
    let to = rev["id"].as_str().unwrap().to_string();
    let change = json!({"repository": {"full_name": "acme/app"},
                        "schemaChange": {"fromRevisionId": from, "toRevisionId": to}});
    let (s, v) = hub_delivery(&t, "github", b"p1secret", "g6", &change).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let jid = v["driftJobs"][0].as_str().expect("drift job").to_string();
    let job = t.wait(&jid).await;
    assert_eq!(job["state"], "succeeded", "{job}");
    assert_eq!(job["projectId"], json!(pid));
    let drf = job["result"]["driftCheckId"].as_str().unwrap();
    let check = t
        .ok("GET", &format!("/v1/drift-checks/{drf}/results"), None)
        .await;
    assert_eq!(check["projectId"], json!(pid));
    assert_eq!(
        check["affectedMappingVersions"][0]["mappingVersionId"],
        json!(vid),
        "{check}"
    );
    // Revisions of another project are not drift-checked from this binding.
    let foreign = t
        .ok(
            "POST",
            &format!("/v1/projects/{oid}/schemas"),
            Some(json!({"name": "erp", "format": "jsonschema", "text": ORDER})),
        )
        .await;
    let fr = foreign["revision"]["id"].as_str().unwrap();
    let change = json!({"repository": {"full_name": "acme/app"},
                        "schemaChange": {"fromRevisionId": fr, "toRevisionId": to}});
    let (s, v) = hub_delivery(&t, "github", b"p1secret", "g7", &change).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    assert_eq!(v["driftJobs"], json!([]), "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_managers_bind_webhooks() {
    let d = tmp("hookperm");
    let t = app_idle(
        "hookperm",
        json!({"mode": "team", "auth": team_tokens(&["alice", "bob", "eve"]),
               "webhookSecretsDir": d.to_string_lossy()}),
    )
    .await;
    let (alice, bob, eve) = (bearer("alice"), bearer("bob"), bearer("eve"));
    let a = [("authorization", alice.as_str())];
    let (_, p, _) = t
        .req("POST", "/v1/projects", Some(json!({"name": "p"})), &a)
        .await;
    let pid = p["id"].as_str().unwrap();
    std::fs::create_dir_all(d.join(pid)).unwrap();
    std::fs::write(d.join(pid).join("s"), "x").unwrap();
    t.req(
        "POST",
        &format!("/v1/projects/{pid}/members"),
        Some(json!({"principal": "bob", "role": "Developer"})),
        &a,
    )
    .await;
    let hooks = format!("/v1/projects/{pid}/webhooks");
    let body = json!({"provider": "github", "repository": "acme/app", "secretRef": "s"});
    let (s, _, _) = t
        .req(
            "POST",
            &hooks,
            Some(body.clone()),
            &[("authorization", bob.as_str())],
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = t
        .req(
            "POST",
            &hooks,
            Some(body.clone()),
            &[("authorization", eve.as_str())],
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, v, _) = t.req("POST", &hooks, Some(body), &a).await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
}
