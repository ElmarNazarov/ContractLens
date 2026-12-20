//! Contract tests for schemas/openapi.json (SD-04): the committed document matches its
//! regeneration from the router and request structs, and live responses match the declared
//! status codes, request schemas and response schemas.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use contractlens_server::{api, state};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use tower::ServiceExt;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn spec() -> Value {
    serde_json::from_str(&std::fs::read_to_string(repo().join("schemas/openapi.json")).unwrap())
        .unwrap()
}

#[test]
fn committed_openapi_matches_regeneration() {
    let script = repo().join("scripts/gen-openapi.py");
    let mut ran = None;
    for py in ["python3", "python"] {
        if let Ok(out) = std::process::Command::new(py)
            .arg(&script)
            .arg("--check")
            .output()
        {
            ran = Some(out);
            break;
        }
    }
    let out = ran.expect("python3 (or python) is required to check schemas/openapi.json");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Follow `#/components/schemas/X` references.
fn resolve<'a>(spec: &'a Value, s: &'a Value) -> &'a Value {
    match s["$ref"].as_str() {
        Some(r) => resolve(
            spec,
            &spec["components"]["schemas"][r.rsplit('/').next().unwrap()],
        ),
        None => s,
    }
}

/// A small structural validator: types, required members, closed objects, arrays and refs.
fn check(spec: &Value, schema: &Value, v: &Value, at: &str) -> Result<(), String> {
    let s = resolve(spec, schema);
    if let Some(any) = s["anyOf"].as_array() {
        return if any.iter().any(|a| check(spec, a, v, at).is_ok()) {
            Ok(())
        } else {
            Err(format!("{at}: {v} matches no alternative"))
        };
    }
    if let Some(all) = s["allOf"].as_array() {
        for a in all {
            check(spec, a, v, at)?;
        }
    }
    let types: Vec<&str> = match &s["type"] {
        Value::String(t) => vec![t.as_str()],
        Value::Array(a) => a.iter().filter_map(|t| t.as_str()).collect(),
        _ => vec![],
    };
    let kind = match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    };
    if !types.is_empty()
        && !types.contains(&kind)
        && !(kind == "integer" && types.contains(&"number"))
    {
        return Err(format!("{at}: expected {types:?}, got {v}"));
    }
    if let Some(e) = s["enum"].as_array()
        && !e.contains(v)
    {
        return Err(format!("{at}: {v} not in {e:?}"));
    }
    if let Value::Object(o) = v {
        for r in s["required"].as_array().into_iter().flatten() {
            if !o.contains_key(r.as_str().unwrap()) {
                return Err(format!("{at}: missing required {r}"));
            }
        }
        for (k, x) in o {
            match s["properties"].get(k) {
                Some(ps) => check(spec, ps, x, &format!("{at}.{k}"))?,
                None if s["additionalProperties"] == json!(false) => {
                    return Err(format!("{at}: unknown member {k}"));
                }
                None => {}
            }
        }
    }
    if let (Value::Array(a), Some(items)) = (v, s.get("items")) {
        for (i, x) in a.iter().enumerate() {
            check(spec, items, x, &format!("{at}[{i}]"))?;
        }
    }
    Ok(())
}

struct App {
    router: axum::Router,
    spec: Value,
}

impl App {
    /// Send a request and check it against the operation `path`/`method` of the document:
    /// the request body against its schema and the response against the declared status
    /// codes and schema.
    async fn call(&self, method: &str, uri: &str, path: &str, body: Option<Value>) -> Value {
        let op = &self.spec["paths"][path][method.to_lowercase()];
        assert!(op.is_object(), "{method} {path} is not documented");
        if let Some(b) = &body {
            let schema = &op["requestBody"]["content"]["application/json"]["schema"];
            assert!(schema.is_object(), "{method} {path}: no request schema");
            check(&self.spec, schema, b, "request").unwrap();
        }
        let mut r = Request::builder().method(method).uri(uri);
        if body.is_some() {
            r = r.header("content-type", "application/json");
        }
        let resp = self
            .router
            .clone()
            .oneshot(
                r.body(body.map(|b| Body::from(b.to_string())).unwrap_or_default())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = resp.into_body().collect().await.unwrap().to_bytes();
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let declared = &op["responses"][status.as_str()];
        assert!(
            declared.is_object(),
            "{method} {uri}: status {status} is not declared ({v})"
        );
        let schema = &declared["content"]["application/json"]["schema"];
        check(&self.spec, schema, &v, &format!("{method} {path} {status}")).unwrap();
        v
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn live_responses_match_the_document() {
    let dir = std::env::temp_dir().join(format!("cl-openapi-{}", uuid::Uuid::new_v4().simple()));
    let secrets = dir.join("secrets");
    std::fs::create_dir_all(&secrets).unwrap();
    let cfg: state::Config = serde_json::from_value(
        json!({"dataDir": dir.to_string_lossy(), "webhookSecretsDir": secrets.to_string_lossy()}),
    )
    .unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    let app = App {
        router: api::router(st),
        spec: spec(),
    };
    let p = app
        .call(
            "POST",
            "/v1/projects",
            "/v1/projects",
            Some(json!({"name": "oas"})),
        )
        .await;
    let pid = p["id"].as_str().unwrap();
    std::fs::create_dir_all(secrets.join(pid)).unwrap();
    std::fs::write(secrets.join(pid).join("hook"), "s3cret").unwrap();
    app.call(
        "GET",
        &format!("/v1/projects/{pid}"),
        "/v1/projects/{id}",
        None,
    )
    .await;
    app.call("GET", "/v1/projects?limit=5", "/v1/projects", None)
        .await;
    for (name, title, field) in [("erp", "Order", "id"), ("acc", "Invoice", "ref")] {
        let text = format!(
            r#"{{"title":"{title}","type":"object","required":["{field}"],"properties":{{"{field}":{{"type":"string","maxLength":20}}}}}}"#
        );
        app.call(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            "/v1/projects/{id}/schemas",
            Some(json!({"name": name, "format": "jsonschema", "text": text})),
        )
        .await;
    }
    let mapping = "apiVersion: contractlens.io/v1\nname: o2i\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id]\nmapping:\n  ref: {op: field, path: id}\n";
    let m = app
        .call(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            "/v1/projects/{id}/mappings",
            Some(json!({"text": mapping})),
        )
        .await;
    let mid = m["mapping"]["id"].as_str().unwrap();
    let v = app
        .call(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            "/v1/mappings/{id}/approve",
            Some(json!({"revisionId": m["revision"]["id"]})),
        )
        .await;
    let vid = v["id"].as_str().unwrap();
    let j = app
        .call(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            "/v1/mapping-versions/{id}/verification-jobs",
            Some(json!({"samples": 10})),
        )
        .await;
    app.call(
        "GET",
        &format!("/v1/verification-jobs/{}", j["id"].as_str().unwrap()),
        "/v1/verification-jobs/{id}",
        None,
    )
    .await;
    app.call(
        "GET",
        &format!("/v1/mapping-versions/{vid}/jobs"),
        "/v1/mapping-versions/{id}/jobs",
        None,
    )
    .await;
    // Compile with allowUnverified as the local Owner: 202 and a Job document.
    app.call(
        "POST",
        &format!("/v1/mapping-versions/{vid}/compile"),
        "/v1/mapping-versions/{id}/compile",
        Some(json!({"targets": ["wasm"], "allowUnverified": true})),
    )
    .await;
    app.call(
        "POST",
        &format!("/v1/verification-jobs/{}/cancel", j["id"].as_str().unwrap()),
        "/v1/verification-jobs/{id}/cancel",
        None,
    )
    .await;
    // Problems are declared as the default response.
    let op = &app.spec["paths"]["/v1/projects"]["post"];
    assert_eq!(
        op["responses"]["default"]["content"]["application/problem+json"]["schema"]["$ref"],
        "#/components/schemas/Problem"
    );
    // A misspelled member is rejected by both the document and the server.
    let bad = json!({"targets": ["wasm"], "allow_unverified": true});
    let schema = &app.spec["paths"]["/v1/mapping-versions/{id}/compile"]["post"]["requestBody"]["content"]
        ["application/json"]["schema"];
    assert!(check(&app.spec, schema, &bad, "request").is_err());
    let r = app
        .router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/v1/mapping-versions/{vid}/compile"))
                .header("content-type", "application/json")
                .body(Body::from(bad.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::UNPROCESSABLE_ENTITY);
    app.call(
        "POST",
        &format!("/v1/projects/{pid}/webhooks"),
        "/v1/projects/{id}/webhooks",
        Some(json!({"provider": "github", "repository": "acme/app", "secretRef": "hook"})),
    )
    .await;
    app.call(
        "GET",
        &format!("/v1/projects/{pid}/webhooks"),
        "/v1/projects/{id}/webhooks",
        None,
    )
    .await;
    // Retention, legal hold and deletion (CL-FR-37).
    let ret = format!("/v1/projects/{pid}/retention");
    app.call("GET", &ret, "/v1/projects/{id}/retention", None)
        .await;
    app.call(
        "PUT",
        &ret,
        "/v1/projects/{id}/retention",
        Some(json!({"evidenceDays": 60, "rawDays": 7, "auditDays": 365})),
    )
    .await;
    let hold = format!("/v1/projects/{pid}/legal-hold");
    for on in [true, false] {
        app.call(
            "POST",
            &hold,
            "/v1/projects/{id}/legal-hold",
            Some(json!({"hold": on, "reason": "contract test"})),
        )
        .await;
    }
    let schemas = app
        .call(
            "GET",
            &format!("/v1/projects/{pid}/schemas"),
            "/v1/projects/{id}/schemas",
            None,
        )
        .await;
    let sid = schemas["items"][0]["id"].as_str().unwrap();
    app.call(
        "DELETE",
        &format!("/v1/schemas/{sid}?cascade=true"),
        "/v1/schemas/{id}",
        None,
    )
    .await;
    app.call(
        "DELETE",
        &format!("/v1/projects/{pid}"),
        "/v1/projects/{id}",
        None,
    )
    .await;
}

#[test]
fn problem_codes_cover_the_specified_set() {
    let spec = spec();
    let codes = spec["components"]["schemas"]["Problem"]["properties"]["code"]["enum"].clone();
    // §17.1 stable codes.
    for c in [
        "INVALID_INPUT",
        "POLICY_DENIED",
        "APPROVAL_REQUIRED",
        "CONFLICT",
        "RESOURCE_LIMIT",
        "UNSUPPORTED",
        "INCONCLUSIVE",
        "INTERNAL_ERROR",
    ] {
        assert!(codes.as_array().unwrap().contains(&json!(c)), "{c}");
    }
}

/// CL-FR-31 / CL-FR-33: job GET, the version's job list and /obligations carry the read-only
/// `stale`, `staleReason` and `gate` view, as documented. A drift check that affects the
/// mapping makes the job stale and not gate-eligible; its verdict is not rewritten.
#[tokio::test(flavor = "multi_thread")]
async fn stale_view_matches_the_document() {
    let dir = std::env::temp_dir().join(format!("cl-openapi-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&dir).unwrap();
    let cfg: state::Config =
        serde_json::from_value(json!({"dataDir": dir.to_string_lossy(), "workers": 1})).unwrap();
    let st = Arc::new(state::AppState::new(cfg).await.unwrap());
    contractlens_server::worker::spawn(st.clone());
    let app = App {
        router: api::router(st),
        spec: spec(),
    };
    let p = app
        .call(
            "POST",
            "/v1/projects",
            "/v1/projects",
            Some(json!({"name": "stale"})),
        )
        .await;
    let pid = p["id"].as_str().unwrap();
    let order = |len: u32| {
        format!(
            r#"{{"title":"Order","type":"object","required":["id"],"properties":{{"id":{{"type":"string","maxLength":{len}}}}}}}"#
        )
    };
    let erp = app
        .call(
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            "/v1/projects/{id}/schemas",
            Some(json!({"name": "erp", "format": "jsonschema", "text": order(20)})),
        )
        .await;
    app.call(
        "POST",
        &format!("/v1/projects/{pid}/schemas"),
        "/v1/projects/{id}/schemas",
        Some(json!({"name": "acc", "format": "jsonschema",
            "text": r#"{"title":"Invoice","type":"object","required":["ref"],"properties":{"ref":{"type":"string","maxLength":20}}}"#})),
    )
    .await;
    let mapping = "apiVersion: contractlens.io/v1\nname: o2i\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id]\nmapping:\n  ref: {op: field, path: id}\n";
    let m = app
        .call(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            "/v1/projects/{id}/mappings",
            Some(json!({"text": mapping})),
        )
        .await;
    let mid = m["mapping"]["id"].as_str().unwrap();
    let v = app
        .call(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            "/v1/mappings/{id}/approve",
            Some(json!({"revisionId": m["revision"]["id"]})),
        )
        .await;
    let vid = v["id"].as_str().unwrap();
    let j = app
        .call(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            "/v1/mapping-versions/{id}/verification-jobs",
            Some(json!({"samples": 10})),
        )
        .await;
    let jid = j["id"].as_str().unwrap().to_string();
    let job_uri = format!("/v1/verification-jobs/{jid}");
    let mut done = json!(null);
    for _ in 0..600 {
        done = app
            .call("GET", &job_uri, "/v1/verification-jobs/{id}", None)
            .await;
        if done["state"] == "succeeded" || done["state"] == "failed" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(done["state"], "succeeded", "{done}");
    assert_eq!(done["stale"], false, "{done}");
    assert!(done["staleReason"].is_null(), "{done}");
    let verified = done["result"]["verdict"] == "verified";
    assert_eq!(done["gate"]["eligible"], verified, "{done}");
    let ob = app
        .call(
            "GET",
            &format!("{job_uri}/obligations"),
            "/v1/verification-jobs/{id}/obligations",
            None,
        )
        .await;
    assert_eq!(ob["stale"], false, "{ob}");
    assert_eq!(
        ob["semantics"],
        contractlens_core::SEMANTICS_VERSION,
        "{ob}"
    );
    assert_eq!(ob["compiler"], contractlens_core::COMPILER_VERSION, "{ob}");
    assert_eq!(ob["versionIds"], json!([vid]), "{ob}");
    assert_eq!(ob["irDigests"], json!([v["irDigest"]]), "{ob}");

    // A wider source id no longer fits the target: the drift check invalidates the proof.
    let sid = erp["schema"]["id"].as_str().unwrap();
    let rev = app
        .call(
            "POST",
            &format!("/v1/schemas/{sid}/revisions"),
            "/v1/schemas/{id}/revisions",
            Some(json!({"format": "jsonschema", "text": order(40)})),
        )
        .await;
    let d = app
        .call(
            "POST",
            &format!("/v1/projects/{pid}/drift-checks"),
            "/v1/projects/{id}/drift-checks",
            Some(json!({"fromRevisionId": erp["revision"]["id"], "toRevisionId": rev["id"]})),
        )
        .await;
    assert!(
        !d["affectedMappingVersions"].as_array().unwrap().is_empty(),
        "{d}"
    );
    let stale = app
        .call("GET", &job_uri, "/v1/verification-jobs/{id}", None)
        .await;
    assert_eq!(stale["stale"], true, "{stale}");
    assert!(
        stale["staleReason"]
            .as_str()
            .unwrap()
            .contains("drift check"),
        "{stale}"
    );
    assert_eq!(stale["gate"]["eligible"], false, "{stale}");
    assert!(stale["gate"]["reason"].as_str().is_some(), "{stale}");
    assert_eq!(
        stale["result"]["verdict"], done["result"]["verdict"],
        "verdict rewritten"
    );
    let ob = app
        .call(
            "GET",
            &format!("{job_uri}/obligations"),
            "/v1/verification-jobs/{id}/obligations",
            None,
        )
        .await;
    assert_eq!(
        (&ob["stale"], &ob["gate"]["eligible"]),
        (&json!(true), &json!(false)),
        "{ob}"
    );
    let list = app
        .call(
            "GET",
            &format!("/v1/mapping-versions/{vid}/jobs"),
            "/v1/mapping-versions/{id}/jobs",
            None,
        )
        .await;
    let item = list["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["id"] == json!(jid))
        .unwrap();
    assert_eq!(item["stale"], true, "{item}");
    assert_eq!(item["gate"]["eligible"], false, "{item}");
}
