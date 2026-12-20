//! Server runtime: graceful drain and lease release, crash recovery, cancellation, fair
//! queueing, quotas, readiness, metrics and service principals (CL-FR-38, CL-NFR-15,
//! CL-NFR-16, CL-T-33).
use axum::body::Body;
use axum::http::{Request, StatusCode};
use contractlens_server::{api, auth, db, state, worker};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

struct T {
    app: axum::Router,
    st: state::St,
}

async fn app_idle(name: &str, extra: Value) -> T {
    let d = std::env::temp_dir().join(format!("cl-rt-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    let mut cfg = json!({"dataDir": d.to_string_lossy(), "workers": 2});
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    let cfg: state::Config = serde_json::from_value(cfg).unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    T {
        app: api::router(st.clone())
            .layer(axum::middleware::from_fn(contractlens_server::middleware)),
        st,
    }
}

impl T {
    async fn req(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Value) {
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
        let bytes = r.into_body().collect().await.unwrap().to_bytes();
        let v = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&bytes).to_string()}));
        (status, v)
    }
    async fn ok(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let (s, v) = self.req(method, uri, body, &[]).await;
        assert!(s.is_success(), "{method} {uri}: {s} {v}");
        v
    }
    async fn as_(
        &self,
        who: &str,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let b = format!("Bearer {who}-token");
        self.req(method, uri, body, &[("authorization", &b)]).await
    }
    async fn job(&self, id: &str) -> Value {
        self.st.db.get("job", id).await.unwrap().unwrap()
    }
    async fn events(&self, id: &str) -> Vec<Value> {
        self.st.db.events(id, 0).await.unwrap()
    }
    async fn wait(&self, id: &str, secs: u64) -> Value {
        for _ in 0..secs * 10 {
            let j = self.job(id).await;
            if ["succeeded", "failed", "cancelled"].contains(&j["state"].as_str().unwrap()) {
                return j;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "job {id} did not finish within {secs} s: {}",
            self.job(id).await
        );
    }
    async fn wait_for(&self, id: &str, secs: u64, f: impl Fn(&Value, &[Value]) -> bool) {
        for _ in 0..secs * 20 {
            if f(&self.job(id).await, &self.events(id).await) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!(
            "job {id}: condition not reached within {secs} s: {}",
            self.job(id).await
        );
    }
}

const ORDER: &str = r#"{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}"#;
const INVOICE: &str = r#"{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}"#;
const LOSSY: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, status]\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";

/// A wide record mapping: one obligation per field, so verification takes a while.
fn wide(n: usize) -> (String, String, String) {
    let props = |p: &str| {
        (0..n)
            .map(|i| format!(r#""{p}{i}":{{"type":"integer","minimum":0,"maximum":1000000}}"#))
            .collect::<Vec<_>>()
            .join(",")
    };
    let req = |p: &str| {
        (0..n)
            .map(|i| format!(r#""{p}{i}""#))
            .collect::<Vec<_>>()
            .join(",")
    };
    let src = format!(
        r#"{{"title":"Wide","type":"object","required":[{}],"properties":{{{}}}}}"#,
        req("f"),
        props("f")
    );
    let tgt = format!(
        r#"{{"title":"Out","type":"object","required":[{}],"properties":{{{}}}}}"#,
        req("g"),
        props("g")
    );
    let mut m = String::from(
        "apiVersion: contractlens.io/v1\nname: wide\nsource: src#Wide\ntarget: tgt#Out\nmode: preserve_selected\npreserve: [",
    );
    m.push_str(
        &(0..n)
            .map(|i| format!("f{i}"))
            .collect::<Vec<_>>()
            .join(", "),
    );
    m.push_str("]\nmapping:\n");
    for i in 0..n {
        m.push_str(&format!("  g{i}: {{op: field, path: f{i}}}\n"));
    }
    (src, tgt, m)
}

/// Project + schemas + approved mapping version; returns (project id, version id).
async fn version(
    t: &T,
    src: &str,
    tgt: &str,
    mapping: &str,
    names: (&str, &str),
) -> (String, String) {
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "rt"})))
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    for (name, text) in [(names.0, src), (names.1, tgt)] {
        t.ok(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": name, "format": "jsonschema", "text": text})),
        )
        .await;
    }
    let m = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": mapping})),
        )
        .await;
    assert_eq!(m["revision"]["ok"], json!(true), "{m}");
    let ver = t
        .ok(
            "POST",
            &format!(
                "/v1/mappings/{}/approve",
                m["mapping"]["id"].as_str().unwrap()
            ),
            Some(json!({"revisionId": m["revision"]["id"]})),
        )
        .await;
    (pid, ver["id"].as_str().unwrap().to_string())
}

async fn verify_job(t: &T, vid: &str, body: Option<Value>) -> String {
    let j = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            body,
        )
        .await;
    j["id"].as_str().unwrap().to_string()
}

fn obligation_events(evs: &[Value]) -> usize {
    evs.iter().filter(|e| e["type"] == "obligation").count()
}

// ------------------------------------------------------------------ drain and recovery

#[tokio::test(flavor = "multi_thread")]
async fn draining_worker_releases_its_job_and_another_worker_finishes_it() {
    let t = app_idle("drain", json!({"workers": 1})).await;
    let (s, g, m) = wide(40);
    let (_, vid) = version(&t, &s, &g, &m, ("src", "tgt")).await;
    let jid = verify_job(&t, &vid, Some(json!({"samples": 20000}))).await;
    let pool = worker::spawn(t.st.clone());
    t.wait_for(&jid, 60, |j, evs| {
        j["state"] == "running" && obligation_events(evs) >= 1
    })
    .await;
    // Drain with no grace: the running job goes back to the queue at once.
    pool.drain(Duration::ZERO).await;
    let j = t.job(&jid).await;
    assert_eq!(j["state"], "queued", "{j}");
    assert!(j["lease"].is_null(), "{j}");
    assert_eq!(
        j["attempts"],
        json!(0),
        "the drained attempt is not counted: {j}"
    );
    assert_eq!(j["releases"], json!(1), "{j}");
    assert!(j["result"].is_null() && j["finishedAt"].is_null(), "{j}");
    let evs = t.events(&jid).await;
    assert!(evs.iter().any(|e| e["type"] == "released"), "{evs:?}");
    assert!(
        !evs.iter()
            .any(|e| ["succeeded", "failed", "cancelled"]
                .contains(&e["type"].as_str().unwrap_or(""))),
        "no terminal state may be written by the drained worker: {evs:?}"
    );
    // A second worker (another replica after the rollout) claims it and finishes.
    let _pool2 = worker::spawn(t.st.clone());
    let j = t.wait(&jid, 300).await;
    assert_eq!(j["state"], "succeeded", "{j}");
    assert_eq!(j["attempts"], json!(1), "{j}");
}

#[tokio::test(flavor = "multi_thread")]
async fn draining_worker_lets_a_short_job_finish_within_the_grace_period() {
    let t = app_idle("drain-grace", json!({"workers": 1})).await;
    let (_, vid) = version(&t, ORDER, INVOICE, LOSSY, ("erp", "acc")).await;
    let jid = verify_job(&t, &vid, None).await;
    let pool = worker::spawn(t.st.clone());
    t.wait_for(&jid, 60, |j, _| j["state"] != "queued").await;
    pool.drain(Duration::from_secs(120)).await;
    let j = t.job(&jid).await;
    assert_eq!(j["state"], "succeeded", "{j}");
    assert!(j.get("releases").is_none(), "{j}");
}

#[tokio::test(flavor = "multi_thread")]
async fn crashed_worker_job_is_recovered() {
    let t = app_idle("crash", json!({})).await;
    let (_, vid) = version(&t, ORDER, INVOICE, LOSSY, ("erp", "acc")).await;
    let jid = verify_job(&t, &vid, None).await;
    // A worker claims the job and dies: its lease (0 ms here, leaseMs in production) lapses.
    let dead = t.st.db.claim_job("dead-worker", 0).await.unwrap().unwrap();
    assert_eq!(dead["id"], json!(jid));
    tokio::time::sleep(Duration::from_millis(5)).await;
    let before =
        contractlens_server::metrics::REGISTRY.value("contractlens_lease_expired_total", &[]);
    let started = std::time::Instant::now();
    let _pool = worker::spawn(t.st.clone());
    let j = t.wait(&jid, 120).await;
    assert_eq!(j["state"], "succeeded", "{j}");
    assert_eq!(j["attempts"], json!(2), "{j}");
    assert_ne!(j["lease"]["owner"], "dead-worker");
    assert!(started.elapsed() < Duration::from_secs(120));
    assert!(
        contractlens_server::metrics::REGISTRY.value("contractlens_lease_expired_total", &[])
            > before
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn running_cancel_stops_the_verifier() {
    let t = app_idle("cancel", json!({"workers": 1})).await;
    let (s, g, m) = wide(40);
    let (_, vid) = version(&t, &s, &g, &m, ("src", "tgt")).await;
    let jid = verify_job(&t, &vid, Some(json!({"samples": 20000}))).await;
    let _pool = worker::spawn(t.st.clone());
    t.wait_for(&jid, 60, |_, evs| obligation_events(evs) >= 1)
        .await;
    t.ok("POST", &format!("/v1/verification-jobs/{jid}/cancel"), None)
        .await;
    let cancelled_at = std::time::Instant::now();
    let j = t.wait(&jid, 120).await;
    assert_eq!(j["state"], "cancelled", "{j}");
    // Cancellation is cooperative between obligations: the in-flight obligation completes.
    assert!(cancelled_at.elapsed() < Duration::from_secs(60));
    let evs = t.events(&jid).await;
    let total = evs
        .iter()
        .find(|e| e["type"] == "obligation")
        .and_then(|e| e["total"].as_u64())
        .unwrap() as usize;
    let results = j["result"]["report"]["results"].as_array().unwrap();
    let cancelled: Vec<&Value> = results
        .iter()
        .filter(|r| {
            r["reason"]
                .as_str()
                .is_some_and(|x| x.contains("cancelled"))
        })
        .collect();
    assert!(!cancelled.is_empty(), "{j}");
    assert!(
        cancelled.iter().all(|r| r["status"] == "UNKNOWN"),
        "a cancelled obligation is never PROVED"
    );
    assert!(
        obligation_events(&evs) < total || !cancelled.is_empty(),
        "fewer obligations decided than planned"
    );
    assert_ne!(j["result"]["verdict"], "verified", "{j}");
}

// ------------------------------------------------------------------ readiness and streams

#[tokio::test(flavor = "multi_thread")]
async fn ready_fails_while_draining_and_event_streams_end() {
    let t = app_idle("ready", json!({})).await;
    let (s, v) = t.req("GET", "/ready", None, &[]).await;
    assert_eq!((s, v["status"].clone()), (StatusCode::OK, json!("ready")));
    let (_, vid) = version(&t, ORDER, INVOICE, LOSSY, ("erp", "acc")).await;
    let jid = verify_job(&t, &vid, None).await; // stays queued: no worker
    let app = t.app.clone();
    let uri = format!("/v1/verification-jobs/{jid}/events");
    let stream = tokio::spawn(async move {
        let r = app
            .oneshot(Request::builder().uri(uri).body(Body::empty()).unwrap())
            .await
            .unwrap();
        String::from_utf8_lossy(&r.into_body().collect().await.unwrap().to_bytes()).to_string()
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    t.st.lifecycle.begin_drain();
    let raw = tokio::time::timeout(Duration::from_secs(5), stream)
        .await
        .expect("the stream ends when the drain begins")
        .unwrap();
    assert!(raw.contains("event: queued"), "{raw}");
    assert!(
        raw.contains("event: end") && raw.contains("shutdown"),
        "{raw}"
    );
    let (s, v) = t.req("GET", "/ready", None, &[]).await;
    assert_eq!(
        (s, v["status"].clone()),
        (StatusCode::SERVICE_UNAVAILABLE, json!("draining"))
    );
    let (s, _) = t.req("GET", "/health", None, &[]).await;
    assert_eq!(s, StatusCode::OK, "liveness stays up while draining");
}

// ------------------------------------------------------------------ fair queue

fn queued(id: &str, pid: &str) -> Value {
    json!({"id": id, "projectId": pid, "kind": "verification", "state": "queued", "input": {}, "attempts": 0,
           "cancelRequested": false, "result": null, "error": null, "createdAt": db::now_ms()})
}

#[tokio::test(flavor = "multi_thread")]
async fn a_burst_in_one_project_does_not_starve_another() {
    let t = app_idle("fair", json!({})).await;
    let d = &t.st.db;
    for _ in 0..10 {
        let id = db::new_id("job");
        d.put("job", &id, "prj_a", &queued(&id, "prj_a"))
            .await
            .unwrap();
    }
    tokio::time::sleep(Duration::from_millis(3)).await;
    let b = db::new_id("job");
    d.put("job", &b, "prj_b", &queued(&b, "prj_b"))
        .await
        .unwrap();
    let first = d
        .claim_job_capped("w1", 60_000, 100)
        .await
        .unwrap()
        .unwrap();
    let second = d
        .claim_job_capped("w2", 60_000, 100)
        .await
        .unwrap()
        .unwrap();
    assert!(
        first["id"] == json!(b) || second["id"] == json!(b),
        "B's job is claimed within the first two claims: {} {}",
        first["projectId"],
        second["projectId"]
    );
    // With a running cap of 1, project A gets no second concurrent job.
    let third = d.claim_job_capped("w3", 60_000, 1).await.unwrap();
    assert!(third.is_none(), "{third:?}");
    // A per-project override (set by an operator) raises the cap for that project only.
    d.upsert("project_quota", "pq_a", "prj_a", |q| {
        q["limits"] = json!({"maxRunningJobs": 2});
        true
    })
    .await
    .unwrap();
    let fourth = d.claim_job_capped("w4", 60_000, 1).await.unwrap().unwrap();
    assert_eq!(fourth["projectId"], "prj_a");
}

// ------------------------------------------------------------------ quotas

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_job_posts_never_exceed_the_queue_limit() {
    let t = app_idle("admit", json!({"maxQueuedJobsPerProject": 5})).await;
    let (_, vid) = version(&t, ORDER, INVOICE, LOSSY, ("erp", "acc")).await;
    let uri = format!("/v1/mapping-versions/{vid}/verification-jobs");
    let mut tasks = vec![];
    for _ in 0..20 {
        let app = t.app.clone();
        let uri = uri.clone();
        tasks.push(tokio::spawn(async move {
            app.oneshot(
                Request::builder()
                    .method("POST")
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
        }));
    }
    let mut accepted = 0;
    let mut limited = 0;
    for task in tasks {
        match task.await.unwrap() {
            StatusCode::ACCEPTED => accepted += 1,
            StatusCode::TOO_MANY_REQUESTS => limited += 1,
            s => panic!("unexpected {s}"),
        }
    }
    assert_eq!((accepted, limited), (5, 15));
}

#[tokio::test(flavor = "multi_thread")]
async fn storage_quota_rejects_the_next_schema_revision() {
    let t = app_idle(
        "storage",
        json!({"quotas": {"maxStorageBytesPerProject": 12000}}),
    )
    .await;
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "s"})))
        .await;
    let pid = p["id"].as_str().unwrap();
    let s = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": "erp", "format": "jsonschema", "text": ORDER})),
        )
        .await;
    let sid = s["schema"]["id"].as_str().unwrap();
    let mut refused = None;
    for _ in 0..50 {
        let (st, v) = t
            .req(
                "POST",
                &format!("/v1/schemas/{sid}/revisions"),
                Some(json!({"format": "jsonschema", "text": ORDER})),
                &[],
            )
            .await;
        if st != StatusCode::CREATED {
            refused = Some((st, v));
            break;
        }
    }
    let (st, v) = refused.expect("the storage quota stops uploads");
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS, "{v}");
    assert_eq!(v["code"], "RESOURCE_LIMIT");
    let q = t
        .ok("GET", &format!("/v1/projects/{pid}/quota"), None)
        .await;
    assert!(q["usage"]["storageBytes"].as_u64().unwrap() <= 12000, "{q}");
    assert_eq!(q["limits"]["maxStorageBytes"], 12000);
    // An operator raises the project's quota; uploads resume.
    let q = t
        .ok(
            "PUT",
            &format!("/v1/projects/{pid}/quota"),
            Some(json!({"maxStorageBytes": 10_000_000})),
        )
        .await;
    assert_eq!(q["limits"]["maxStorageBytes"], 10_000_000);
    t.ok(
        "POST",
        &format!("/v1/schemas/{sid}/revisions"),
        Some(json!({"format": "jsonschema", "text": ORDER})),
    )
    .await;
}

fn team(names: &[(&str, bool)]) -> Value {
    json!({"mode": "team", "auth": {"tokens": names.iter().map(|(n, op)| json!({"sha256": auth::token_hash(&format!("{n}-token")), "principal": n, "operator": op})).collect::<Vec<_>>()}})
}

#[tokio::test(flavor = "multi_thread")]
async fn profiles_above_the_default_need_an_approver_and_memory_is_capped() {
    let t = app_idle(
        "profile",
        team(&[("owner", false), ("dev", false), ("ops", true)]),
    )
    .await;
    let (_, p) = t
        .as_("owner", "POST", "/v1/projects", Some(json!({"name": "p"})))
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    t.as_(
        "owner",
        "POST",
        &format!("/v1/projects/{pid}/members"),
        Some(json!({"principal": "dev", "role": "Developer"})),
    )
    .await;
    for (name, text) in [("erp", ORDER), ("acc", INVOICE)] {
        let (s, v) = t
            .as_(
                "dev",
                "POST",
                &format!("/v1/projects/{pid}/schemas"),
                Some(json!({"name": name, "format": "jsonschema", "text": text})),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
    }
    let (_, m) = t
        .as_(
            "dev",
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": LOSSY})),
        )
        .await;
    let (_, ver) = t
        .as_(
            "owner",
            "POST",
            &format!(
                "/v1/mappings/{}/approve",
                m["mapping"]["id"].as_str().unwrap()
            ),
            Some(json!({"revisionId": m["revision"]["id"]})),
        )
        .await;
    let uri = format!(
        "/v1/mapping-versions/{}/verification-jobs",
        ver["id"].as_str().unwrap()
    );
    let big = json!({"profile": {"maxVectorItems": 8, "timeoutMs": 120000, "memoryMb": 1024, "maxObligations": 100, "totalBudgetMs": 1800000}});
    let (s, v) = t.as_("dev", "POST", &uri, Some(big.clone())).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::FORBIDDEN, json!("POLICY_DENIED")),
        "{v}"
    );
    let (s, v) = t.as_("owner", "POST", &uri, Some(big)).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    let mem = json!({"profile": {"maxVectorItems": 8, "timeoutMs": 60000, "memoryMb": 4096, "maxObligations": 100, "totalBudgetMs": 1800000}});
    let (s, v) = t.as_("owner", "POST", &uri, Some(mem)).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::UNPROCESSABLE_ENTITY, json!("RESOURCE_LIMIT")),
        "{v}"
    );
    let small = json!({"profile": {"maxVectorItems": 8, "timeoutMs": 30000, "memoryMb": 512, "maxObligations": 50, "totalBudgetMs": 600000}});
    let (s, v) = t.as_("dev", "POST", &uri, Some(small)).await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");
    // Quotas: members read them, only instance operators set them.
    let (s, _) = t
        .as_("dev", "GET", &format!("/v1/projects/{pid}/quota"), None)
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = t
        .as_(
            "owner",
            "PUT",
            &format!("/v1/projects/{pid}/quota"),
            Some(json!({"maxQueuedJobs": 500})),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v) = t
        .as_(
            "ops",
            "PUT",
            &format!("/v1/projects/{pid}/quota"),
            Some(json!({"maxQueuedJobs": 1})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let (s, v) = t.as_("owner", "POST", &uri, None).await;
    assert_eq!(
        (s, v["code"].clone()),
        (StatusCode::TOO_MANY_REQUESTS, json!("RESOURCE_LIMIT")),
        "{v}"
    );
    let audit = t
        .as_("owner", "GET", &format!("/v1/projects/{pid}/audit"), None)
        .await
        .1;
    assert!(
        audit["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|a| a["action"] == "project.quota"),
        "{audit}"
    );
}

// ------------------------------------------------------------------ drift invalidation

#[tokio::test(flavor = "multi_thread")]
async fn drift_marks_every_job_stale_however_many_there_are() {
    // A tiny page size makes the scan page many times (the old code took one capped page).
    db::LIST_PAGE.store(2, std::sync::atomic::Ordering::Relaxed);
    let t = app_idle("drift-pages", json!({})).await;
    let (pid, vid) = version(&t, ORDER, INVOICE, LOSSY, ("erp", "acc")).await;
    let mut ids = vec![];
    for _ in 0..7 {
        let id = db::new_id("job");
        let doc = json!({"id": id, "projectId": pid, "kind": "verification", "state": "succeeded", "input": {"versionIds": [vid]},
                         "result": {"verdict": "verified"}, "attempts": 1});
        t.st.db.put("job", &id, &pid, &doc).await.unwrap();
        ids.push(id);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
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
    db::LIST_PAGE.store(1000, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        d["affectedMappingVersions"][0]["staleJobs"]
            .as_array()
            .unwrap()
            .len(),
        7,
        "{d}"
    );
    let newest = t.job(ids.last().unwrap()).await;
    assert!(
        newest["staleAt"].is_u64(),
        "the newest job is stale too: {newest}"
    );
}

// ------------------------------------------------------------------ metrics

#[tokio::test(flavor = "multi_thread")]
async fn metrics_expose_queue_depth_and_job_counters_to_operators_only() {
    let t = app_idle("metrics", team(&[("owner", false), ("ops", true)])).await;
    let (_, p) = t
        .as_(
            "owner",
            "POST",
            "/v1/projects",
            Some(json!({"name": "SECRET-PROJECT-NAME", "allowSelfApproval": true})),
        )
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    for (name, text) in [("erp", ORDER), ("acc", INVOICE)] {
        t.as_(
            "owner",
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": name, "format": "jsonschema", "text": text})),
        )
        .await;
    }
    let (_, m) = t
        .as_(
            "owner",
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": LOSSY})),
        )
        .await;
    let (_, ver) = t
        .as_(
            "owner",
            "POST",
            &format!(
                "/v1/mappings/{}/approve",
                m["mapping"]["id"].as_str().unwrap()
            ),
            Some(json!({"revisionId": m["revision"]["id"]})),
        )
        .await;
    let vid = ver["id"].as_str().unwrap();
    let (_, j) = t
        .as_(
            "owner",
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            None,
        )
        .await;
    let (_, queued) = t.as_("ops", "GET", "/metrics", None).await;
    let text = queued["raw"].as_str().unwrap().to_string();
    assert!(text.contains("contractlens_queue_depth 1"), "{text}");
    let _pool = worker::spawn(t.st.clone());
    t.wait(j["id"].as_str().unwrap(), 120).await;
    let (s, body) = t.as_("ops", "GET", "/metrics", None).await;
    assert_eq!(s, StatusCode::OK);
    let text = body["raw"].as_str().unwrap();
    assert!(text.contains("contractlens_queue_depth 0"), "{text}");
    assert!(
        text.contains("contractlens_jobs{kind=\"verification\",state=\"succeeded\"} 1"),
        "{text}"
    );
    assert!(
        text.contains("contractlens_obligations_total{status=\"COUNTEREXAMPLE\"}"),
        "{text}"
    );
    assert!(
        text.contains(
            "contractlens_job_duration_seconds_count{kind=\"verification\",outcome=\"succeeded\"}"
        ),
        "{text}"
    );
    for forbidden in ["SECRET-PROJECT-NAME", &pid, vid, "Order", "Invoice", "paid"] {
        assert!(
            !text.contains(forbidden),
            "metrics must not carry {forbidden}"
        );
    }
    let (s, _) = t.as_("owner", "GET", "/metrics", None).await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "metrics are for instance operators"
    );
    let (s, _) = t.req("GET", "/metrics", None, &[]).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

// ------------------------------------------------------------------ service principals

#[tokio::test(flavor = "multi_thread")]
async fn service_principals_are_scoped_short_lived_and_revocable() {
    let t = app_idle("svc", team(&[("owner", false), ("dev", false)])).await;
    let (_, p) = t
        .as_("owner", "POST", "/v1/projects", Some(json!({"name": "p"})))
        .await;
    let (_, q) = t
        .as_("owner", "POST", "/v1/projects", Some(json!({"name": "q"})))
        .await;
    let (pid, qid) = (
        p["id"].as_str().unwrap().to_string(),
        q["id"].as_str().unwrap().to_string(),
    );
    t.as_(
        "owner",
        "POST",
        &format!("/v1/projects/{pid}/members"),
        Some(json!({"principal": "dev", "role": "Developer"})),
    )
    .await;
    let (s, v) = t
        .as_(
            "dev",
            "POST",
            &format!("/v1/projects/{pid}/service-principals"),
            Some(json!({"name": "ci"})),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::FORBIDDEN,
        "only managers create service principals: {v}"
    );
    let (s, v) = t
        .as_(
            "owner",
            "POST",
            &format!("/v1/projects/{pid}/service-principals"),
            Some(json!({"name": "ci", "role": "Reviewer"})),
        )
        .await;
    assert_eq!(
        s,
        StatusCode::UNPROCESSABLE_ENTITY,
        "no approving service principals: {v}"
    );
    let (s, sp) = t
        .as_(
            "owner",
            "POST",
            &format!("/v1/projects/{pid}/service-principals"),
            Some(json!({"name": "ci", "ttlSeconds": 3600})),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{sp}");
    assert!(sp.get("tokenSha256").is_none(), "{sp}");
    let tok = sp["token"].as_str().unwrap().to_string();
    let spid = sp["id"].as_str().unwrap().to_string();
    let with = |tok: &str| format!("Bearer {tok}");
    let (s, _) = t
        .req(
            "GET",
            &format!("/v1/projects/{pid}"),
            None,
            &[("authorization", &with(&tok))],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": "erp", "format": "jsonschema", "text": ORDER})),
            &[("authorization", &with(&tok))],
        )
        .await;
    assert_eq!(s, StatusCode::CREATED);
    let (s, _) = t
        .req(
            "GET",
            &format!("/v1/projects/{qid}"),
            None,
            &[("authorization", &with(&tok))],
        )
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND, "scoped to its own project");
    let (s, _) = t
        .req(
            "POST",
            &format!("/v1/projects/{pid}/members"),
            Some(json!({"principal": "x", "role": "Owner"})),
            &[("authorization", &with(&tok))],
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    // A forged token for the same principal is refused.
    let forged = format!("{}{}", &tok[..tok.len() - 4], "0000");
    let (s, _) = t
        .req(
            "GET",
            &format!("/v1/projects/{pid}"),
            None,
            &[("authorization", &with(&forged))],
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // Rotation: the old token stops at once, the new one works.
    let (s, rot) = t
        .as_(
            "owner",
            "POST",
            &format!("/v1/service-principals/{spid}/rotate"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{rot}");
    let tok2 = rot["token"].as_str().unwrap().to_string();
    let (s, _) = t
        .req(
            "GET",
            &format!("/v1/projects/{pid}"),
            None,
            &[("authorization", &with(&tok))],
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = t
        .req(
            "GET",
            &format!("/v1/projects/{pid}"),
            None,
            &[("authorization", &with(&tok2))],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    // Expiry.
    t.st.db
        .update("service_principal", &spid, |d| {
            d["expiresAt"] = json!(db::now_ms() - 1);
            true
        })
        .await
        .unwrap();
    let (s, _) = t
        .req(
            "GET",
            &format!("/v1/projects/{pid}"),
            None,
            &[("authorization", &with(&tok2))],
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "expired");
    let (_, rot) = t
        .as_(
            "owner",
            "POST",
            &format!("/v1/service-principals/{spid}/rotate"),
            Some(json!({"ttlSeconds": 600})),
        )
        .await;
    let tok3 = rot["token"].as_str().unwrap().to_string();
    let (s, _) = t
        .req(
            "GET",
            &format!("/v1/projects/{pid}"),
            None,
            &[("authorization", &with(&tok3))],
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    // Revocation takes effect on the next request, without a restart.
    let (s, rv) = t
        .as_(
            "owner",
            "POST",
            &format!("/v1/service-principals/{spid}/revoke"),
            None,
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{rv}");
    let (s, _) = t
        .req(
            "GET",
            &format!("/v1/projects/{pid}"),
            None,
            &[("authorization", &with(&tok3))],
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = t
        .as_(
            "owner",
            "POST",
            &format!("/v1/service-principals/{spid}/rotate"),
            None,
        )
        .await;
    assert_eq!(
        s,
        StatusCode::CONFLICT,
        "a revoked principal cannot be revived"
    );
    let (_, proj) = t
        .as_("owner", "GET", &format!("/v1/projects/{pid}"), None)
        .await;
    assert!(
        proj["members"].get(format!("svc:{spid}")).is_none(),
        "{proj}"
    );
    let (_, list) = t
        .as_(
            "owner",
            "GET",
            &format!("/v1/projects/{pid}/service-principals"),
            None,
        )
        .await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1);
    assert!(list["items"][0].get("tokenSha256").is_none());
    let audit = t
        .as_("owner", "GET", &format!("/v1/projects/{pid}/audit"), None)
        .await
        .1;
    let actions: Vec<&str> = audit["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|a| a["action"].as_str())
        .collect();
    for a in [
        "service_principal.create",
        "service_principal.rotate",
        "service_principal.revoke",
    ] {
        assert!(actions.contains(&a), "{actions:?}");
    }
}

// ------------------------------------------------------------------ webhook secret rotation

async fn hub(t: &T, secret: &[u8], delivery: &str, body: &Value) -> StatusCode {
    use hmac::{KeyInit, Mac};
    let body = body.to_string();
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret).unwrap();
    mac.update(body.as_bytes());
    let sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
    let r = Request::builder()
        .method("POST")
        .uri("/v1/webhooks/github")
        .header("x-hub-signature-256", sig)
        .header("x-github-delivery", delivery)
        .header("x-github-event", "push")
        .body(Body::from(body))
        .unwrap();
    t.app.clone().oneshot(r).await.unwrap().status()
}

#[tokio::test(flavor = "multi_thread")]
async fn webhook_secrets_rotate_with_an_overlap_and_without_a_restart() {
    let d = std::env::temp_dir().join(format!("cl-rt-hookrot-{}", uuid::Uuid::new_v4().simple()));
    let dir = d.join("secrets");
    std::fs::create_dir_all(&dir).unwrap();
    let instance = d.join("instance");
    std::fs::write(&instance, "inst-old\n").unwrap();
    let t = app_idle(
        "hookrot",
        json!({"webhookSecretsDir": dir.to_string_lossy(), "webhookSecretFile": instance.to_string_lossy()}),
    )
    .await;
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "h"})))
        .await;
    let pid = p["id"].as_str().unwrap();
    std::fs::create_dir_all(dir.join(pid)).unwrap();
    std::fs::write(dir.join(pid).join("app"), "bind-old").unwrap();
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/webhooks"),
        Some(json!({"provider": "github", "repository": "acme/app", "secretRef": "app"})),
    )
    .await;
    let push = |n: u32| json!({"ref": format!("refs/heads/b{n}"), "repository": {"full_name": "acme/app"}});
    assert_eq!(
        hub(&t, b"bind-old", "d1", &push(1)).await,
        StatusCode::ACCEPTED
    );
    // Rotation step 1: new secret in place, the old one kept as `.previous`.
    std::fs::write(dir.join(pid).join("app.previous"), "bind-old").unwrap();
    std::fs::write(dir.join(pid).join("app"), "bind-new").unwrap();
    std::fs::write(d.join("instance.previous"), "inst-old").unwrap();
    std::fs::write(&instance, "inst-new").unwrap();
    for (n, k) in [
        (2, "bind-old"),
        (3, "bind-new"),
        (4, "inst-old"),
        (5, "inst-new"),
    ] {
        assert_eq!(
            hub(&t, k.as_bytes(), &format!("d{n}"), &push(n)).await,
            StatusCode::ACCEPTED,
            "{k}"
        );
    }
    // A delivery matching current and previous of one binding is recorded once.
    let events =
        t.st.db
            .list("webhook_event", Some(pid), None, 100)
            .await
            .unwrap();
    assert_eq!(events.len(), 3, "{events:?}");
    // Step 2: the previous secrets are removed; only the new ones verify.
    std::fs::remove_file(dir.join(pid).join("app.previous")).unwrap();
    std::fs::remove_file(d.join("instance.previous")).unwrap();
    assert_eq!(
        hub(&t, b"bind-old", "d6", &push(6)).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        hub(&t, b"inst-old", "d7", &push(7)).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        hub(&t, b"bind-new", "d8", &push(8)).await,
        StatusCode::ACCEPTED
    );
    let before = contractlens_server::metrics::REGISTRY.value(
        "contractlens_webhook_rejections_total",
        &[("reason", "replay")],
    );
    assert_eq!(
        hub(&t, b"bind-new", "d9", &push(8)).await,
        StatusCode::CONFLICT
    );
    assert!(
        contractlens_server::metrics::REGISTRY.value(
            "contractlens_webhook_rejections_total",
            &[("reason", "replay")]
        ) > before
    );
}

// ------------------------------------------------------------------ bundle replay job

#[tokio::test(flavor = "multi_thread")]
async fn bundle_replay_runs_as_a_worker_job() {
    let t = app_idle("replay", json!({})).await;
    let (_, vid) = version(&t, ORDER, INVOICE, LOSSY, ("erp", "acc")).await;
    let jid = verify_job(&t, &vid, None).await;
    let _pool = worker::spawn(t.st.clone());
    assert_eq!(t.wait(&jid, 120).await["state"], "succeeded");
    let b = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            Some(json!({"allowUnverified": true, "verificationJobId": jid})),
        )
        .await;
    let bid = b["id"].as_str().unwrap();
    // Without replay: checked in the request (digests, signature), no job.
    let v = t
        .ok(
            "POST",
            &format!("/v1/bundles/{bid}/verify"),
            Some(json!({})),
        )
        .await;
    assert_eq!(v["valid"], true, "{v}");
    assert!(v.get("jobId").is_none(), "{v}");
    // With replay: a bundle_replay job on a worker; the request waits for its result.
    let v = t
        .ok(
            "POST",
            &format!("/v1/bundles/{bid}/verify"),
            Some(json!({"replay": true})),
        )
        .await;
    assert_eq!(v["valid"], true, "{v}");
    let rj = t.job(v["jobId"].as_str().unwrap()).await;
    assert_eq!(rj["kind"], "bundle_replay", "{rj}");
    assert_eq!(rj["state"], "succeeded", "{rj}");
    assert_eq!(rj["input"]["bundleId"], json!(bid));
}
