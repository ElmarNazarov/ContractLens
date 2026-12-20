//! Schema import and drift through the API: imports and diffs run on the blocking pool, so a
//! nesting bomb is a LIMIT_DEPTH diagnostic while the server keeps serving (CL-NFR-02), and
//! drift documents classify annotation changes and list the obligations they can invalidate
//! (CL-FR-26).
use axum::body::Body;
use axum::http::{Request, StatusCode};
use contractlens_server::{api, state};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const ORDER: &str = r#"{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}"#;
const INVOICE: &str = r#"{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}"#;
const MAPPING: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id]\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";

#[derive(Clone)]
struct T {
    app: axum::Router,
}

async fn app(name: &str) -> T {
    let d = std::env::temp_dir().join(format!("cl-api-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    let cfg: state::Config =
        serde_json::from_value(json!({"dataDir": d.to_string_lossy(), "workers": 2})).unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    T {
        app: api::router(st).layer(axum::middleware::from_fn(contractlens_server::middleware)),
    }
}

impl T {
    async fn req(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut b = Request::builder().method(method).uri(uri);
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
        let (s, v) = self.req(method, uri, body).await;
        assert!(s.is_success(), "{method} {uri}: {s} {v}");
        v
    }
    async fn schema_id(&self, pid: &str, name: &str) -> Value {
        let schemas = self
            .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
            .await;
        schemas["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .unwrap()
            .clone()
    }
}

async fn project(t: &T) -> String {
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "demo"})))
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    for (name, text) in [("erp", ORDER), ("acc", INVOICE)] {
        t.ok(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": name, "format": "jsonschema", "text": text})),
        )
        .await;
    }
    pid
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn validate_bomb_is_a_diagnostic_and_the_server_keeps_serving() {
    let t = app("bomb").await;
    let pid = project(&t).await;
    let sid = t.schema_id(&pid, "erp").await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let n = 100_000;
    let bomb = format!("type Q {{ f: {}Int{} }}", "[".repeat(n), "]".repeat(n));
    let mut tasks = vec![];
    for _ in 0..4 {
        let (t, sid, bomb) = (t.clone(), sid.clone(), bomb.clone());
        tasks.push(tokio::spawn(async move {
            t.ok(
                "POST",
                &format!("/v1/schemas/{sid}/validate"),
                Some(json!({"format": "graphql", "text": bomb})),
            )
            .await
        }));
    }
    // Other requests are served while the imports run.
    let h = t.ok("GET", "/health", None).await;
    assert_eq!(h["status"], "ok");
    for task in tasks {
        let v = task.await.unwrap();
        assert_eq!(v["valid"], false, "{v}");
        assert!(
            v["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|d| d["code"] == "LIMIT_DEPTH"),
            "{v}"
        );
    }
    let p = t.ok("GET", &format!("/v1/projects/{pid}"), None).await;
    assert_eq!(p["id"], json!(pid));
}

/// Approve the mapping and return its version id.
async fn approved_version(t: &T, pid: &str) -> String {
    let m = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": MAPPING})),
        )
        .await;
    let mid = m["mapping"]["id"].as_str().unwrap().to_string();
    let revs = t
        .ok("GET", &format!("/v1/mappings/{mid}/revisions"), None)
        .await;
    let rev = revs["items"][0]["id"].as_str().unwrap().to_string();
    let v = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": rev})),
        )
        .await;
    v["id"].as_str().unwrap().to_string()
}

async fn drift_to(t: &T, pid: &str, text: &str) -> Value {
    let erp = t.schema_id(pid, "erp").await;
    let old = erp["latestRevisionId"].as_str().unwrap().to_string();
    let nr = t
        .ok(
            "POST",
            &format!("/v1/schemas/{}/revisions", erp["id"].as_str().unwrap()),
            Some(json!({"format": "jsonschema", "text": text})),
        )
        .await;
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/drift-checks"),
        Some(json!({"fromRevisionId": old, "toRevisionId": nr["id"]})),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn drift_classifies_annotation_changes_and_lists_obligations() {
    let t = app("drift-ann").await;
    let pid = project(&t).await;
    let vid = approved_version(&t, &pid).await;
    // A meaning change of a read source field: re-verify, not breaking.
    let meaning = ORDER.replace(
        r#""status":{"type":"string","enum":["new","paid","void"]}"#,
        r#""status":{"type":"string","enum":["new","paid","void"],"x-meaning":"payment state"}"#,
    );
    let d = drift_to(&t, &pid, &meaning).await;
    let change = d["diff"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "annotation_changed")
        .unwrap_or_else(|| panic!("{d}"))
        .clone();
    assert_eq!(change["impact"], "reverify");
    let a = d["affectedMappingVersions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["mappingVersionId"] == json!(vid))
        .unwrap_or_else(|| panic!("{d}"))
        .clone();
    assert_eq!(a["status"], "reverify", "{a}");
    let imp = a["impactedObligations"].as_array().unwrap();
    let i = imp.iter().find(|i| i["path"] == "status").unwrap();
    assert_eq!(i["breaking"], false);
    let obs: Vec<&str> = i["obligations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_str().unwrap())
        .collect();
    assert!(
        obs.contains(&"totality") && obs.contains(&"domain_sat"),
        "{obs:?}"
    );
    assert!(
        i["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["output"] == "state"),
        "{i}"
    );
    // A PII change of a read source field is breaking.
    let pii = meaning.replace(
        r#""x-meaning":"payment state""#,
        r#""x-meaning":"payment state","x-pii":true"#,
    );
    let d = drift_to(&t, &pid, &pii).await;
    assert!(
        d["diff"]["changes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["kind"] == "annotation_changed" && c["impact"] == "breaking"),
        "{d}"
    );
}

/// A revision that only changes `x-currency-field` of a read field is a breaking drift: the
/// linked verification job is marked stale (CL-FR-26, CL-NFR-17).
#[tokio::test(flavor = "multi_thread")]
async fn currency_field_change_marks_the_linked_verification_job_stale() {
    let t = app("drift-cur").await;
    let pid = project(&t).await;
    let vid = approved_version(&t, &pid).await;
    let job = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            None,
        )
        .await;
    // No worker runs in this app: the job stays queued, and a queued job of the version is
    // invalidated like a finished one.
    let jid = job["id"].as_str().unwrap().to_string();
    let cur = ORDER.replace(
        r#""id":{"type":"string","maxLength":20}"#,
        r#""id":{"type":"string","maxLength":20,"x-currency-field":"status"}"#,
    );
    assert_ne!(cur, ORDER);
    let d = drift_to(&t, &pid, &cur).await;
    let change = d["diff"]["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "annotation_changed")
        .unwrap_or_else(|| panic!("{d}"))
        .clone();
    assert_eq!(change["impact"], "breaking", "{change}");
    let a = d["affectedMappingVersions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["mappingVersionId"] == json!(vid))
        .unwrap_or_else(|| panic!("{d}"))
        .clone();
    assert_eq!(a["status"], "breaking", "{a}");
    assert!(
        a["staleJobs"].as_array().unwrap().contains(&json!(jid)),
        "{a}"
    );
    let j = t
        .ok("GET", &format!("/v1/verification-jobs/{jid}"), None)
        .await;
    assert!(j["staleAt"].is_number(), "{j}");
}
