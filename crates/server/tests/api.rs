//! REST API acceptance tests: full mapping lifecycle, policies, auth and webhooks.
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
    _dir: std::path::PathBuf,
}

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cl-api-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn app(name: &str, extra: Value) -> T {
    let d = tmp(name);
    let mut cfg = json!({"dataDir": d.to_string_lossy(), "workers": 2});
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    let cfg: state::Config = serde_json::from_value(cfg).unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    contractlens_server::worker::spawn(st.clone());
    T {
        app: api::router(st).layer(axum::middleware::from_fn(contractlens_server::middleware)),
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
}
