//! Privacy canaries (CL-NFR-14, CL-FR-37): marker strings planted where user content and
//! credentials live (schema descriptions, examples, field defaults, a PII field, secret files,
//! bearer tokens) must never surface in server logs (stderr of the real binary, debug level),
//! problem bodies, the audit export, metrics, requests to the AI worker or the exported bundle.
//! Enum literals and field names are structure, sent by design, and carry no canary.
use axum::response::IntoResponse;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_contractlens-server");

const DESC: &str = "CANARY-DESC-5b1e93";
const EXAMPLE: &str = "CANARY-EXAMPLE-0d93aa";
const DEFAULT: &str = "CANARY-DEFAULT-77c2f0";
const PII: &str = "CANARY-PII-41aa07";
const TOKEN: &str = "cltok-CANARY-TOKEN-a9f0c1";
const WRONG_TOKEN: &str = "cltok-CANARY-WRONG-55e1d2";
const AI_TOKEN: &str = "CANARY-AITOKEN-3c3c4d";
const WEBHOOK_SECRET: &str = "CANARY-WEBHOOK-e2e2b8";
const SIGNING_SEED: &str = "c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00c0ffee00";

fn order_schema() -> String {
    json!({
        "title": "Order", "description": DESC, "type": "object", "required": ["id", "status"],
        "properties": {
            "id": {"type": "string", "maxLength": 20, "description": DESC, "examples": [EXAMPLE]},
            "status": {"type": "string", "enum": ["new", "paid", "void"], "default": "new"},
            "note": {"type": "string", "maxLength": 40, "default": DEFAULT, "examples": [EXAMPLE]},
            "email": {"type": "string", "maxLength": 60, "x-pii": true, "default": PII, "description": DESC, "examples": [PII]}
        }
    })
    .to_string()
}
const INVOICE: &str = r#"{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}"#;
const MAPPING: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, status]\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Http {
    base: String,
    c: reqwest::Client,
}

impl Http {
    async fn call(
        &self,
        method: &str,
        path: &str,
        token: &str,
        body: Option<Value>,
    ) -> (u16, Vec<u8>) {
        let mut r = self
            .c
            .request(method.parse().unwrap(), format!("{}{path}", self.base))
            .bearer_auth(token);
        if let Some(b) = body {
            r = r.json(&b);
        }
        let resp = r.send().await.unwrap();
        let s = resp.status().as_u16();
        (s, resp.bytes().await.unwrap().to_vec())
    }
    async fn json(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let (s, b) = self.call(method, path, TOKEN, body).await;
        assert!(
            (200..300).contains(&s),
            "{method} {path}: {s} {}",
            String::from_utf8_lossy(&b)
        );
        serde_json::from_slice(&b).unwrap()
    }
}

fn assert_clean(what: &str, text: &str, canaries: &[&str]) {
    for c in canaries {
        assert!(!text.contains(c), "{what} contains the canary {c}:\n{text}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn canaries_never_leave_through_logs_problems_audit_metrics_ai_requests_or_bundles() {
    let d = std::env::temp_dir().join(format!("cl-canary-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    let file = |name: &str, text: &str| {
        let p = d.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().to_string()
    };
    // Fake AI worker that records every request body.
    let seen: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(vec![]));
    let rec = seen.clone();
    // The worker reports a provider inside the deployment, so "local" consent admits it.
    let fake = axum::Router::new()
        .route(
            "/health",
            axum::routing::get(|| async {
                axum::Json(json!({"status": "ok", "provider": "fake", "locality": "local"}))
            }),
        )
        .route(
            "/v1/suggest",
            axum::routing::post(move |h: axum::http::HeaderMap, body: String| {
                let rec = rec.clone();
                async move {
                    let auth = h
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or("")
                        .to_string();
                    rec.lock().unwrap().push((auth, body));
                    axum::Json(json!({"draft": MAPPING, "provider": "fake", "redactions": 0}))
                        .into_response()
                }
            }),
        );
    let ai = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ai_addr = ai.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(ai, fake).await.unwrap() });

    let port = free_port();
    let cfg = json!({
        "mode": "team",
        "bind": format!("127.0.0.1:{port}"),
        "dataDir": d.join("data").to_string_lossy(),
        "auth": {"tokensFile": file("tokens", &format!("admin:{}:operator\n", contractlens_server::auth::token_hash(TOKEN)))},
        "aiWorkerUrl": format!("http://{ai_addr}"),
        "aiWorkerTokenFile": file("ai-token", AI_TOKEN),
        "webhookSecretFile": file("webhook-secret", WEBHOOK_SECRET),
        "signingKeyFile": file("signing.key", SIGNING_SEED),
    });
    let cfg_path = file("server.json", &cfg.to_string());
    let mut child = Command::new(BIN)
        .args(["--config", &cfg_path])
        .env_remove("CONTRACTLENS_DATABASE_URL")
        .env("CONTRACTLENS_LOG_FORMAT", "json")
        .env("CONTRACTLENS_LOG", "debug")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let logs = Arc::new(Mutex::new(String::new()));
    for pipe in [
        Box::new(child.stderr.take().unwrap()) as Box<dyn std::io::Read + Send>,
        Box::new(child.stdout.take().unwrap()),
    ] {
        let l = logs.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                let mut g = l.lock().unwrap();
                g.push_str(&line);
                g.push('\n');
            }
        });
    }
    let start = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "server did not start: {}",
            logs.lock().unwrap()
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let h = Http {
        base: format!("http://127.0.0.1:{port}"),
        c: reqwest::Client::new(),
    };
    let credentials = [TOKEN, WRONG_TOKEN, AI_TOKEN, WEBHOOK_SECRET, SIGNING_SEED];
    let content = [DESC, EXAMPLE, DEFAULT, PII];
    let everything: Vec<&str> = credentials.iter().chain(content.iter()).copied().collect();
    let mut problems = String::new();

    // A project that consents to model-backed suggestions.
    let p = h
        .json(
            "POST",
            "/v1/projects",
            Some(json!({"name": "canary", "aiConsent": true, "allowSelfApproval": true})),
        )
        .await;
    let pid = p["id"].as_str().unwrap().to_string();
    for (name, text) in [("erp", order_schema()), ("acc", INVOICE.to_string())] {
        h.json(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": name, "format": "jsonschema", "text": text})),
        )
        .await;
    }
    let m = h
        .json(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": MAPPING})),
        )
        .await;
    let mid = m["mapping"]["id"].as_str().unwrap().to_string();

    // Failing requests: their problem bodies are collected and checked.
    for (method, path, token, body) in [
        ("GET", "/v1/projects".to_string(), WRONG_TOKEN, None),
        ("GET", format!("/v1/projects/{pid}"), WRONG_TOKEN, None),
        (
            "POST",
            format!("/v1/projects/{pid}/schemas"),
            TOKEN,
            Some(
                json!({"name": "bad", "format": "jsonschema", "text": format!("{{\"description\": \"{DESC}\", ")}),
            ),
        ),
        (
            "POST",
            format!("/v1/mappings/{mid}/suggestions"),
            TOKEN,
            Some(json!({"source": "nope#X", "target": "acc#Invoice"})),
        ),
        ("GET", "/v1/bundles/bdl_missing".to_string(), TOKEN, None),
    ] {
        let (s, b) = h.call(method, &path, token, body).await;
        assert!(s >= 400, "{method} {path}: {s}");
        problems.push_str(&String::from_utf8_lossy(&b));
        problems.push('\n');
    }

    // Model-backed suggestion: names, types and annotations only.
    let sug = h
        .json(
            "POST",
            &format!("/v1/mappings/{mid}/suggestions"),
            Some(json!({"source": "erp#Order", "target": "acc#Invoice", "useModel": true})),
        )
        .await;
    assert_eq!(sug["origin"], "model", "{sug}");
    let requests = seen.lock().unwrap().clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].0,
        format!("Bearer {AI_TOKEN}"),
        "the AI worker gets its own token"
    );
    let ai_body = &requests[0].1;
    assert!(
        ai_body.contains("\"email\""),
        "field names are sent: {ai_body}"
    );
    assert_clean("the AI request body", ai_body, &everything);

    // Verification, bundle export (signed).
    let revs = h
        .json("GET", &format!("/v1/mappings/{mid}/revisions"), None)
        .await;
    let ver = h
        .json(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": revs["items"][0]["id"]})),
        )
        .await;
    let vid = ver["id"].as_str().unwrap().to_string();
    let job = h
        .json(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            None,
        )
        .await;
    let jid = job["id"].as_str().unwrap().to_string();
    let mut j = Value::Null;
    for _ in 0..600 {
        j = h
            .json("GET", &format!("/v1/verification-jobs/{jid}"), None)
            .await;
        if ["succeeded", "failed", "cancelled"].contains(&j["state"].as_str().unwrap_or("")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(j["state"], "succeeded", "{j}");
    let (_, ev) = h
        .call(
            "GET",
            &format!("/v1/verification-jobs/{jid}/events"),
            TOKEN,
            None,
        )
        .await;
    assert_clean("job events", &String::from_utf8_lossy(&ev), &everything);
    let (_, wit) = h
        .call(
            "GET",
            &format!("/v1/verification-jobs/{jid}/witnesses"),
            TOKEN,
            None,
        )
        .await;
    assert_clean("witnesses", &String::from_utf8_lossy(&wit), &everything);
    let bundle = h
        .json(
            "POST",
            &format!("/v1/mapping-versions/{vid}/bundle"),
            Some(json!({"allowUnverified": true, "verificationJobId": jid})),
        )
        .await;
    assert_eq!(bundle["signed"], true, "{bundle}");
    let (s, zip) = h
        .call(
            "GET",
            &format!("/v1/bundles/{}/download", bundle["id"].as_str().unwrap()),
            TOKEN,
            None,
        )
        .await;
    assert_eq!(s, 200);
    let opened = contractlens_compile::bundle::verify(&zip, &[], false).unwrap();
    let mut bundle_text = String::new();
    for (path, bytes) in &opened.files {
        bundle_text.push_str(path);
        bundle_text.push('\n');
        bundle_text.push_str(&String::from_utf8_lossy(bytes));
        bundle_text.push('\n');
    }
    // The bundle carries the schema IR (field defaults included, as the importer keeps them)
    // for replay; descriptions, examples and every credential stay out.
    assert_clean(
        "the bundle",
        &bundle_text,
        &[
            TOKEN,
            WRONG_TOKEN,
            AI_TOKEN,
            WEBHOOK_SECRET,
            SIGNING_SEED,
            DESC,
            EXAMPLE,
        ],
    );
    assert_clean(
        "the raw bundle zip",
        &String::from_utf8_lossy(&zip),
        &credentials,
    );

    // Webhooks: a valid and a forged delivery.
    for (secret, delivery) in [(WEBHOOK_SECRET, "w1"), ("CANARY-FORGED-KEY", "w2")] {
        use hmac::{KeyInit, Mac};
        let body =
            json!({"ref": "refs/heads/main", "repository": {"full_name": "acme/app"}}).to_string();
        let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(body.as_bytes());
        let r =
            h.c.post(format!("{}/v1/webhooks/github", h.base))
                .header(
                    "x-hub-signature-256",
                    format!("sha256={}", hex::encode(mac.finalize().into_bytes())),
                )
                .header("x-github-delivery", delivery)
                .body(body)
                .send()
                .await
                .unwrap();
        let s = r.status().as_u16();
        let b = r.text().await.unwrap();
        if s >= 400 {
            problems.push_str(&b);
        }
    }

    // Audit export and metrics.
    let (s, audit) = h
        .call(
            "GET",
            &format!("/v1/projects/{pid}/audit/export"),
            TOKEN,
            None,
        )
        .await;
    assert_eq!(s, 200);
    let audit = String::from_utf8_lossy(&audit).to_string();
    assert!(audit.contains("mapping.suggest.model"), "{audit}");
    assert_clean("the audit export", &audit, &everything);
    let (s, metrics) = h.call("GET", "/metrics", TOKEN, None).await;
    assert_eq!(s, 200);
    let metrics = String::from_utf8_lossy(&metrics).to_string();
    assert!(
        metrics.contains("contractlens_provider_calls_total{outcome=\"ok\"} 1"),
        "{metrics}"
    );
    assert_clean("metrics", &metrics, &everything);
    assert_clean("problem bodies", &problems, &everything);

    // Logs: the whole stderr of the process, at debug level, after a clean shutdown.
    Command::new("sh")
        .args(["-c", &format!("kill -TERM {}", child.id())])
        .status()
        .unwrap();
    let t = Instant::now();
    while child.try_wait().unwrap().is_none() && t.elapsed() < Duration::from_secs(30) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let _ = child.kill();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let logs = logs.lock().unwrap().clone();
    assert!(
        logs.contains("\"request\""),
        "request lines are logged: {logs}"
    );
    assert!(
        logs.contains("/v1/mappings/{id}/suggestions"),
        "routes are templates: {logs}"
    );
    assert_clean("server logs", &logs, &everything);
}
