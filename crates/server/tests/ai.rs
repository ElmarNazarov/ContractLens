//! AI paths against a fake AI worker (an OpenAI-compatible provider stands behind the real
//! worker; here the worker itself is faked and records what the API sends): consent and
//! locality gates, redaction canaries, untrusted model output, budget, audit and repairs
//! (CL-FR-09, CL-FR-27, CL-FR-34, CL-NFR-14, CL-T-08).
use axum::body::Body;
use axum::extract::Path;
use axum::http::{Request, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use contractlens_server::{api, state};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

/// Source schema with privacy canaries in every place that must not reach a model:
/// descriptions, examples, defaults, regex patterns, PII field annotations and secret-like
/// free text.
const SHOP: &str = r#"{"title":"Order","type":"object","required":["id","status","total"],"properties":{
 "id":{"type":"string","maxLength":20,"x-identity":true,"description":"CANARY-DESC alice.canary@example.com","examples":["CANARY-EXAMPLE-1"],"default":"CANARY-DEFAULT"},
 "status":{"type":"string","enum":["new","paid","void"]},
 "total":{"type":"integer","x-unit":"EUR","x-meaning":"api_key: sk-canary-meaning"},
 "email":{"type":"string","x-pii":true,"x-meaning":"customer bob.canary@example.com","pattern":"^CANARYPATTERN"},
 "note":{"type":"string","pattern":"^NOTECANARY[0-9]+$","format":"password=hunter2canary"}}}"#;
const LEDGER: &str = r#"{"title":"Entry","type":"object","required":["id","state"],"properties":{
 "id":{"type":"string","maxLength":20},
 "state":{"type":"string","enum":["open","done"]},
 "total":{"type":"integer","x-unit":"USD"}}}"#;
const CANARIES: [&str; 9] = [
    "CANARY-DESC",
    "alice.canary",
    "CANARY-EXAMPLE-1",
    "CANARY-DEFAULT",
    "sk-canary-meaning",
    "bob.canary",
    "CANARYPATTERN",
    "NOTECANARY",
    "hunter2canary",
];
const BASE: &str = "apiVersion: contractlens.io/v1\nname: shop-ledger\nsource: shop#Order\ntarget: ledger#Entry\nmode: preserve_selected\npreserve: [id, status]\nmapping:\n  id: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";

type Handler = Arc<dyn Fn(&str, &Value) -> (u16, Value) + Send + Sync>;

/// A fake AI worker: `/health` reports `locality` (or nothing), `/v1/*` answers with `h` and
/// records every request body.
struct Fake {
    url: String,
    seen: Arc<Mutex<Vec<(String, Value)>>>,
}

impl Fake {
    fn calls(&self, path: &str) -> Vec<Value> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p == path)
            .map(|(_, b)| b.clone())
            .collect()
    }
}

async fn fake(locality: Option<&'static str>, h: Handler) -> Fake {
    let seen: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let s2 = seen.clone();
    let app = Router::new()
        .route(
            "/health",
            get(move || async move {
                match locality {
                    Some(l) => Json(json!({"status": "ok", "provider": "fake", "locality": l})),
                    None => Json(json!({"status": "ok"})),
                }
            }),
        )
        .route(
            "/v1/{*rest}",
            post(move |Path(rest): Path<String>, Json(b): Json<Value>| {
                let (seen, h) = (s2.clone(), h.clone());
                async move {
                    seen.lock().unwrap().push((rest.clone(), b.clone()));
                    let (code, v) = h(&rest, &b);
                    (StatusCode::from_u16(code).unwrap(), Json(v))
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    Fake {
        url: format!("http://{addr}"),
        seen,
    }
}

fn reply(v: Value) -> Handler {
    Arc::new(move |_: &str, _: &Value| (200, v.clone()))
}

struct T {
    app: Router,
    st: state::St,
    pid: String,
    mid: String,
}

async fn app(name: &str, worker: Option<&Fake>, extra: Value) -> T {
    let d = std::env::temp_dir().join(format!("cl-ai-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    let mut cfg = json!({"dataDir": d.to_string_lossy(), "workers": 1});
    if let Some(w) = worker {
        cfg["aiWorkerUrl"] = json!(w.url);
    }
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    let cfg: state::Config = serde_json::from_value(cfg).unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    let mut t = T {
        app: api::router(st.clone())
            .layer(axum::middleware::from_fn(contractlens_server::middleware)),
        st,
        pid: String::new(),
        mid: String::new(),
    };
    let p = t
        .ok(
            "POST",
            "/v1/projects",
            Some(json!({"name": "ai", "aiConsent": true})),
        )
        .await;
    t.pid = p["id"].as_str().unwrap().to_string();
    for (n, text) in [("shop", SHOP), ("ledger", LEDGER)] {
        t.ok(
            "POST",
            &format!("/v1/projects/{}/schemas", t.pid),
            Some(json!({"name": n, "format": "jsonschema", "text": text})),
        )
        .await;
    }
    let m = t
        .ok(
            "POST",
            &format!("/v1/projects/{}/mappings", t.pid),
            Some(json!({"text": BASE})),
        )
        .await;
    t.mid = m["mapping"]["id"].as_str().unwrap().to_string();
    t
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
    async fn suggest(&self, use_model: bool) -> (StatusCode, Value) {
        self.req(
            "POST",
            &format!("/v1/mappings/{}/suggestions", self.mid),
            Some(json!({"source": "shop#Order", "target": "ledger#Entry", "useModel": use_model})),
        )
        .await
    }
    async fn consent(&self, c: Value) {
        self.st
            .db
            .update("project", &self.pid, |v| {
                v["aiConsent"] = c.clone();
                true
            })
            .await
            .unwrap();
    }
    async fn count(&self, kind: &str) -> usize {
        self.st
            .db
            .list(kind, Some(&self.pid), None, 100_000)
            .await
            .unwrap()
            .len()
    }
    async fn audit(&self, action: &str) -> Vec<Value> {
        let mut v: Vec<Value> = self
            .st
            .db
            .list("audit", Some(&self.pid), None, 100_000)
            .await
            .unwrap()
            .into_iter()
            .filter(|a| a["action"] == action)
            .collect();
        v.sort_by_key(|a| a["at"].as_i64());
        v
    }
}

fn codes(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|d| d["code"].as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread")]
async fn deterministic_suggestions_are_typed_candidates_and_never_stored() {
    let t = app("det", None, json!({})).await;
    let (revs, vers) = (
        t.count("mapping_revision").await,
        t.count("mapping_version").await,
    );
    let (s, v) = t.suggest(false).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["origin"], "deterministic");
    assert_eq!(v["reviewRequired"], json!(true));
    assert_eq!(v["stored"], json!(false));
    assert!(v["suggestionId"].as_str().unwrap().starts_with("sug"));
    let cands = v["candidates"].as_array().unwrap();
    let id = cands
        .iter()
        .find(|c| c["target"] == "id" && c["selected"] == json!(true))
        .expect("a selected candidate for id");
    assert_eq!(id["origin"], "deterministic");
    assert_eq!(id["expr"], json!({"op": "field", "path": "id"}));
    assert_eq!(id["exact"], json!(true));
    assert_eq!(id["rank"], json!(1));
    assert_eq!(id["sourceRefs"][0]["schema"], "shop");
    assert_eq!(id["sourceRefs"][0]["path"], "id");
    assert_eq!(
        id["sourceRefs"][0]["schemaRevisionId"],
        v["source"]["schemaRevisionId"]
    );
    assert!(
        id["evidence"]
            .as_array()
            .unwrap()
            .contains(&json!({"kind": "rule", "ref": "name:exact"}))
    );
    // The status/state labels share nothing: a question, never a guessed case.
    assert!(
        v["questions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|q| q["about"] == "state"),
        "{v}"
    );
    // A unit conflict is no exact match and carries a question.
    let total = cands.iter().find(|c| c["target"] == "total").unwrap();
    assert_eq!(total["exact"], json!(false), "{total}");
    assert_eq!(total["typeCheck"]["ok"], json!(false));
    assert!(codes(&total["typeCheck"]["diagnostics"]).contains(&"TYPE_UNIT_MISMATCH".into()));
    // The draft is a projection of the selected candidates, checked against pinned revisions.
    let draft = v["draft"].as_str().unwrap();
    assert!(draft.contains("source: \"shop#Order\""), "{draft}");
    assert!(draft.contains("review before approval"), "{draft}");
    assert!(v["typeCheck"]["ok"].is_boolean());
    assert_eq!(t.count("mapping_revision").await, revs);
    assert_eq!(t.count("mapping_version").await, vers);
}

#[tokio::test(flavor = "multi_thread")]
async fn model_requests_carry_no_canaries_and_offer_the_deterministic_candidates() {
    let w = fake(
        Some("local"),
        reply(json!({"provider": "fake", "locality": "local", "redactions": 0, "ranking": [], "candidates": [], "questions": []})),
    )
    .await;
    let t = app("canary", Some(&w), json!({})).await;
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["origin"], "model");
    assert_eq!(v["locality"], "local");
    let sent = w.calls("suggest");
    assert_eq!(sent.len(), 1);
    let text = sent[0].to_string();
    for c in CANARIES {
        assert!(
            !text.contains(c),
            "canary {c} reached the AI worker: {text}"
        );
    }
    // PII fields are reduced to their kind; units survive for review.
    let fields = sent[0]["source"]["type"]["fields"].as_array().unwrap();
    let email = fields.iter().find(|f| f["name"] == "email").unwrap();
    assert_eq!(email["pii"], json!(true));
    assert_eq!(email["type"], json!({"kind": "string"}));
    let total = fields.iter().find(|f| f["name"] == "total").unwrap();
    assert_eq!(total["annotations"]["unit"], "EUR");
    // The deterministic candidates and the evidence catalog are offered, ids d1..dn.
    let offered = sent[0]["candidates"].as_array().unwrap();
    assert!(
        offered
            .iter()
            .any(|c| c["id"] == "d1" && c["target"] == "id")
    );
    assert!(
        sent[0]["evidence"]
            .as_array()
            .unwrap()
            .contains(&json!({"kind": "source_field", "ref": "id"}))
    );
    assert_eq!(sent[0]["policy"]["allowExternal"], json!(false));
    // Attempt and outcome are audited with sizes, never content.
    let attempt = t.audit("mapping.suggest.model.attempt").await;
    assert_eq!(attempt.len(), 1);
    assert_eq!(
        attempt[0]["details"]["bytesSent"],
        json!(sent[0].to_string().len())
    );
    let done = t.audit("mapping.suggest.model").await;
    assert_eq!(done[0]["details"]["outcome"], "ok");
    for a in [&attempt[0], &done[0]] {
        let s = a["details"].to_string();
        assert!(!s.contains("shop#Order") && !s.contains("status"), "{s}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn model_candidates_that_fail_the_type_check_are_rejected_and_never_approvable() {
    // (a) a field the source lacks; (b) an EUR amount copied into a USD field.
    let w = fake(
        Some("local"),
        reply(json!({"provider": "fake", "candidates": [
            {"target": "id", "expr": {"op": "field", "path": "ghost"}, "evidence": [{"kind": "target_field", "ref": "id"}]},
            {"target": "total", "expr": {"op": "field", "path": "total"}, "evidence": [{"kind": "source_field", "ref": "total"}]},
        ]})),
    )
    .await;
    let t = app("ghost", Some(&w), json!({})).await;
    let (revs, vers) = (
        t.count("mapping_revision").await,
        t.count("mapping_version").await,
    );
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let rejected = v["rejected"].as_array().unwrap();
    let diag = |target: &str| {
        let r = rejected
            .iter()
            .find(|r| r["target"] == target)
            .unwrap_or_else(|| panic!("{target} not rejected: {v}"));
        assert_eq!(r["code"], "TYPE_CHECK_FAILED");
        codes(&r["diagnostics"])
    };
    assert!(diag("id").contains(&"TYPE_UNKNOWN_FIELD".into()));
    assert!(diag("total").contains(&"TYPE_UNIT_MISMATCH".into()));
    assert!(
        !v["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["origin"] == "model")
    );
    let draft = v["draft"].as_str().unwrap();
    assert!(!draft.contains("ghost"), "{draft}");
    // The unit conflict leaves only a failing candidate for `total`: the draft says so.
    assert_eq!(v["typeCheck"]["ok"], json!(false), "{v}");
    assert!(codes(&v["typeCheck"]["diagnostics"]).contains(&"TYPE_UNIT_MISMATCH".into()));
    assert_eq!(t.count("mapping_revision").await, revs);
    assert_eq!(t.count("mapping_version").await, vers);
    // Pasting the model's proposal as a revision yields ok=false, which cannot be approved.
    let ghost = BASE.replace("{op: field, path: id}", "{op: field, path: ghost}");
    let r = t
        .ok(
            "POST",
            &format!("/v1/mappings/{}/revisions", t.mid),
            Some(json!({"text": ghost})),
        )
        .await;
    assert_eq!(r["ok"], json!(false), "{r}");
    let (s, e) = t
        .req(
            "POST",
            &format!("/v1/mappings/{}/approve", t.mid),
            Some(json!({"revisionId": r["id"]})),
        )
        .await;
    assert!(
        s == StatusCode::BAD_REQUEST || s == StatusCode::UNPROCESSABLE_ENTITY,
        "{s} {e}"
    );
    assert_eq!(t.count("mapping_version").await, vers);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_draft_for_another_scope_is_reported_and_weakening_is_flagged() {
    let other = BASE.replace("source: shop#Order", "source: hr#Salary");
    let w = fake(
        Some("local"),
        reply(json!({"provider": "fake", "draft": other})),
    )
    .await;
    let t = app("scope", Some(&w), json!({})).await;
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["typeCheck"]["ok"], json!(false));
    assert!(codes(&v["typeCheck"]["diagnostics"]).contains(&"SUGGESTION_SCOPE_MISMATCH".into()));
    assert!(
        v["draft"]
            .as_str()
            .unwrap()
            .contains("source: \"shop#Order\"")
    );
    assert_eq!(
        t.audit("mapping.suggest.model").await[0]["details"]["outcome"],
        "scope_mismatch"
    );

    let weak = BASE.replace(
        "preserve: [id, status]",
        "preserve: [id, {path: status, equiv: [[paid, void]]}]\nlossPolicy: {allow: [status]}",
    );
    let w = fake(
        Some("local"),
        reply(json!({"provider": "fake", "draft": weak})),
    )
    .await;
    let t = app("weak", Some(&w), json!({})).await;
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["weakensContract"], json!(true), "{v}");
    let ws = v["weakenings"].to_string();
    assert!(
        ws.contains("lossPolicy.allow") && ws.contains("status"),
        "{ws}"
    );
    // Never applied: the rendered draft declares no loss, equivalence or domain.
    let draft = v["draft"].as_str().unwrap();
    for k in ["lossPolicy", "equiv", "domain", "complement"] {
        assert!(!draft.contains(k), "{k} in {draft}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn consent_and_locality_gate_every_model_call() {
    let w = fake(Some("external"), reply(json!({"provider": "fake"}))).await;
    let t = app("consent", Some(&w), json!({})).await;
    // Legacy `true` reads as local: an external provider is refused before anything is sent.
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::FORBIDDEN, "{v}");
    assert_eq!(v["code"], "POLICY_DENIED");
    t.consent(json!("local")).await;
    assert_eq!(t.suggest(true).await.0, StatusCode::FORBIDDEN);
    assert!(w.calls("suggest").is_empty());
    let denied = t.audit("mapping.suggest.model").await;
    assert_eq!(denied.len(), 2);
    assert!(
        denied
            .iter()
            .all(|a| a["details"]["outcome"] == "denied_locality")
    );
    t.consent(json!("off")).await;
    assert_eq!(t.suggest(true).await.0, StatusCode::FORBIDDEN);
    // Events of the same millisecond have no defined order, so count outcomes instead.
    let denied = t.audit("mapping.suggest.model").await;
    let count = |outcome: &str| {
        denied
            .iter()
            .filter(|a| a["details"]["outcome"] == outcome)
            .count()
    };
    assert_eq!(denied.len(), 3);
    assert_eq!((count("denied_locality"), count("denied_consent")), (2, 1));
    t.consent(json!("external")).await;
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["locality"], "external");
    assert_eq!(
        w.calls("suggest")[0]["policy"]["allowExternal"],
        json!(true)
    );

    // A worker that does not report its locality counts as external.
    let silent = fake(None, reply(json!({"provider": "fake"}))).await;
    let t = app("silent", Some(&silent), json!({})).await;
    t.consent(json!("local")).await;
    assert_eq!(t.suggest(true).await.0, StatusCode::FORBIDDEN);
    assert!(silent.calls("suggest").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn provider_failures_are_a_fixed_502_and_still_audited() {
    let w = fake(
        Some("local"),
        Arc::new(|_: &str, _: &Value| {
            (500, json!({"detail": "upstream leaked sk-upstream-secret"}))
        }),
    )
    .await;
    let t = app("fail", Some(&w), json!({})).await;
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::BAD_GATEWAY, "{v}");
    assert!(!v.to_string().contains("sk-upstream-secret"), "{v}");
    assert_eq!(t.audit("mapping.suggest.model.attempt").await.len(), 1);
    let out = t.audit("mapping.suggest.model").await;
    assert_eq!(out[0]["details"]["outcome"], "provider_error");
    assert!(out[0]["details"]["bytesSent"].as_u64().unwrap() > 0);
    // A non-object answer is unusable, reported the same way.
    let w = fake(Some("local"), reply(json!(["not", "an", "object"]))).await;
    let t = app("unusable", Some(&w), json!({})).await;
    assert_eq!(t.suggest(true).await.0, StatusCode::BAD_GATEWAY);
    assert_eq!(
        t.audit("mapping.suggest.model").await[0]["details"]["outcome"],
        "unusable"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_daily_budget_limits_model_calls() {
    let w = fake(Some("local"), reply(json!({"provider": "fake"}))).await;
    let t = app(
        "budget",
        Some(&w),
        json!({"quotas": {"maxModelCallsPerDay": 1}}),
    )
    .await;
    assert_eq!(t.suggest(true).await.0, StatusCode::OK);
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::TOO_MANY_REQUESTS, "{v}");
    assert_eq!(v["code"], "RESOURCE_LIMIT");
    assert_eq!(w.calls("suggest").len(), 1);
    // Both events may carry the same millisecond, so their order is not defined.
    let events = t.audit("mapping.suggest.model").await;
    let exceeded = events
        .iter()
        .filter(|a| a["details"]["outcome"] == "budget_exceeded")
        .count();
    assert_eq!((events.len(), exceeded), (2, 1));
    // Deterministic suggestions need no budget.
    assert_eq!(t.suggest(false).await.0, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn model_evidence_must_come_from_the_request_and_exact_matches_stay_first() {
    let w = fake(
        Some("local"),
        Arc::new(|_: &str, b: &Value| {
            let ids: Vec<Value> = b["candidates"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .enumerate()
                .map(|(i, c)| json!({"id": c["id"], "rank": i + 1, "confidence": 0.5}))
                .collect();
            (200, json!({"provider": "fake", "ranking": ids, "candidates": [
                {"target": "id", "expr": {"op": "concat", "parts": [{"op": "field", "path": "id"}]}, "evidence": [{"kind": "source_field", "ref": "id"}], "confidence": 0.9},
                {"target": "state", "expr": {"op": "map_enum", "value": {"op": "field", "path": "status"}, "cases": {"new": "open", "paid": "done", "void": "done"}},
                 "evidence": [{"kind": "source_field", "ref": "status"}, {"kind": "target_field", "ref": "state"}], "rationale": "labels"},
                {"target": "state", "expr": {"op": "lit", "value": "open"}, "evidence": [{"kind": "rule", "ref": "docs:made-up"}]},
                {"target": "nope", "expr": {"op": "lit", "value": "x"}},
                {"target": "id", "expr": {"op": "filter", "value": {"op": "field", "path": "id"}, "pred": {"op": "lit", "value": true}, "loss": "x"}},
            ], "questions": [{"about": "state", "text": "Is void really done? token=abc123secretsecretsecretsecretsecret"}, {"about": "elsewhere", "text": "?"}]}))
        }),
    )
    .await;
    let t = app("evidence", Some(&w), json!({})).await;
    let (s, v) = t.suggest(true).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    let rejected = v["rejected"].as_array().unwrap();
    let code_of = |c: &str| rejected.iter().filter(|r| r["code"] == c).count();
    assert_eq!(code_of("EVIDENCE_NOT_OFFERED"), 1, "{v}");
    assert_eq!(code_of("UNKNOWN_TARGET"), 1, "{v}");
    assert_eq!(code_of("WEAKENS_CONTRACT"), 1, "{v}");
    let cands = v["candidates"].as_array().unwrap();
    // The exact deterministic candidate keeps rank 1 although the model ranked it last.
    let id1 = cands
        .iter()
        .find(|c| c["target"] == "id" && c["rank"] == json!(1))
        .unwrap();
    assert_eq!(id1["origin"], "deterministic");
    assert_eq!(id1["selected"], json!(true));
    assert!(
        cands
            .iter()
            .any(|c| c["target"] == "id" && c["origin"] == "model")
    );
    // The model's type-checked state mapping is selected over the incomplete deterministic one.
    let st = cands
        .iter()
        .find(|c| c["target"] == "state" && c["selected"] == json!(true))
        .unwrap();
    assert_eq!(st["origin"], "model", "{v}");
    assert_eq!(st["typeCheck"]["ok"], json!(true));
    // Deterministic candidates are never dropped by a model answer.
    let det = cands
        .iter()
        .filter(|c| c["origin"] == "deterministic")
        .count();
    assert_eq!(
        det,
        w.calls("suggest")[0]["candidates"]
            .as_array()
            .unwrap()
            .len()
    );
    // Model questions are bounded to the request's fields and masked.
    let qs = v["questions"].to_string();
    assert!(
        qs.contains("Is void really done?") && !qs.contains("abc123secret"),
        "{qs}"
    );
    assert!(!qs.contains("elsewhere"));
}

async fn verified_job(t: &T) -> String {
    contractlens_server::worker::spawn(t.st.clone());
    let revs = t
        .ok("GET", &format!("/v1/mappings/{}/revisions", t.mid), None)
        .await;
    let rev = revs["items"][0]["id"].as_str().unwrap().to_string();
    let ver = t
        .ok(
            "POST",
            &format!("/v1/mappings/{}/approve", t.mid),
            Some(json!({"revisionId": rev})),
        )
        .await;
    let job = t
        .ok(
            "POST",
            &format!(
                "/v1/mapping-versions/{}/verification-jobs",
                ver["id"].as_str().unwrap()
            ),
            Some(json!({"samples": 200})),
        )
        .await;
    let id = job["id"].as_str().unwrap().to_string();
    for _ in 0..600 {
        let j = t
            .ok("GET", &format!("/v1/verification-jobs/{id}"), None)
            .await;
        if j["state"] == "succeeded" {
            return id;
        }
        assert!(j["state"] != "failed" && j["state"] != "cancelled", "{j}");
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("job {id} did not finish");
}

#[tokio::test(flavor = "multi_thread")]
async fn model_repairs_are_checked_dry_run_and_never_stored() {
    let w = fake(
        Some("local"),
        reply(json!({"provider": "fake", "candidates": [
            // Weakening, although the model says it is not.
            {"patch": {"preserve": ["id", {"path": "status", "equiv": [["paid", "void"]]}]}, "summary": "treat paid and void as equivalent",
             "weakensContract": false, "reviewerRole": "none", "evidence": [{"kind": "source_field", "ref": "status"}]},
            {"patch": {"mapping": {"state": {"op": "field", "path": "ghost"}}}, "summary": "read another field"},
            {"patch": {"apiVersion": "x"}, "summary": "change the version"},
            {"patch": {"mode": "explicit_loss"}, "summary": "x", "evidence": [{"kind": "rule", "ref": "made:up"}]},
        ], "questions": [{"about": "status", "text": "Is void distinct from paid downstream?"}]})),
    )
    .await;
    let t = app("repair", Some(&w), json!({})).await;
    let job = verified_job(&t).await;
    let (revs, vers) = (
        t.count("mapping_revision").await,
        t.count("mapping_version").await,
    );
    // Deterministic repairs need no model and no consent.
    let det = t
        .ok(
            "POST",
            &format!("/v1/verification-jobs/{job}/repairs"),
            Some(json!({"obligation": "collision:status"})),
        )
        .await;
    assert_eq!(det["origin"], "deterministic");
    let kinds = det["repairs"].to_string();
    assert!(
        kinds.contains("approve_equivalence") && kinds.contains("declare_loss"),
        "{kinds}"
    );
    assert!(w.calls("repair").is_empty());
    let (s, e) = t
        .req(
            "POST",
            &format!("/v1/verification-jobs/{job}/repairs"),
            Some(json!({"useModel": true})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");

    let (s, v) = t
        .req(
            "POST",
            &format!("/v1/verification-jobs/{job}/repairs"),
            Some(json!({"obligation": "collision:status", "useModel": true})),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["origin"], "model");
    assert_eq!(v["stored"], json!(false));
    let sent = &w.calls("repair")[0];
    assert_eq!(sent["obligation"]["id"], "collision:status");
    // The witness reaches the worker as its shape only.
    let shape = &sent["witnessShape"];
    assert_eq!(shape["inputs"], json!(2), "{sent}");
    assert!(
        shape["differs"]
            .as_array()
            .unwrap()
            .contains(&json!("status")),
        "{sent}"
    );
    let mut keys: Vec<&String> = shape.as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        ["absent", "differs", "error", "inputs", "kinds", "paths"]
    );
    assert!(sent.get("witness").is_none());
    let cands = v["candidates"].as_array().unwrap();
    assert_eq!(cands.len(), 2, "{v}");
    let eq = &cands[0];
    assert_eq!(eq["weakensContract"], json!(true), "{eq}");
    assert_eq!(eq["reviewerRole"], "domain_reviewer");
    assert_eq!(eq["typeCheck"]["ok"], json!(true), "{eq}");
    assert_eq!(eq["requiresReview"], json!(true));
    assert_eq!(eq["dryRun"]["obligation"]["id"], "collision:status", "{eq}");
    let ghost = &cands[1];
    assert_eq!(ghost["typeCheck"]["ok"], json!(false));
    assert!(codes(&ghost["typeCheck"]["diagnostics"]).contains(&"TYPE_UNKNOWN_FIELD".into()));
    assert_eq!(ghost["dryRun"], Value::Null);
    let rej = v["rejected"].to_string();
    assert!(
        rej.contains("UNUSABLE_PATCH") && rej.contains("EVIDENCE_NOT_OFFERED"),
        "{rej}"
    );
    assert_eq!(v["questions"][0]["about"], "status");
    assert_eq!(t.count("mapping_revision").await, revs);
    assert_eq!(t.count("mapping_version").await, vers);
    let a = t.audit("mapping.repair.model").await;
    assert_eq!(a[0]["details"]["outcome"], "ok");
    assert_eq!(a[0]["details"]["weakensContract"], json!(true));
}
