//! Contract tests for schemas/openapi.json (SD-04): the committed document matches its
//! regeneration from the router and request structs, and live responses match the declared
//! status codes, request schemas and response schemas.
mod support;

use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::PathBuf;
use support::contract::{Checked, contract};
use support::*;
use tower::ServiceExt;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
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

struct App {
    t: T,
}

impl App {
    async fn new(name: &str, extra: Value) -> App {
        App {
            t: app_idle(name, extra).await,
        }
    }

    /// Send a request that must succeed. The request body is checked against its schema here,
    /// the response (status, media type, body) by the shared harness.
    async fn call(&self, method: &str, uri: &str, path: &str, body: Option<Value>) -> Value {
        self.call_as(None, method, uri, path, body).await
    }

    async fn call_as(
        &self,
        who: Option<&str>,
        method: &str,
        uri: &str,
        path: &str,
        body: Option<Value>,
    ) -> Value {
        let c = contract();
        assert_eq!(
            c.template(method, uri.split('?').next().unwrap()),
            Some(path),
            "{method} {uri} is not the documented {path}"
        );
        if let Some(b) = &body {
            let schema = c
                .request_schema(method, path)
                .unwrap_or_else(|| panic!("{method} {path}: no request schema"));
            c.validate(schema, b)
                .unwrap_or_else(|e| panic!("{method} {path}: request {e}"));
        }
        self.t.ok_as(who, method, uri, body).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn live_responses_match_the_document() {
    let secrets = tmp("oas-secrets");
    let app = App::new(
        "oas",
        json!({"webhookSecretsDir": secrets.to_string_lossy()}),
    )
    .await;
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
    // A misspelled member is rejected by both the document and the server.
    let bad = json!({"targets": ["wasm"], "allow_unverified": true});
    let compile = "/v1/mapping-versions/{id}/compile";
    let schema = contract().request_schema("POST", compile).unwrap();
    assert!(contract().validate(schema, &bad).is_err());
    let (s, v) = app
        .t
        .as_(
            None,
            "POST",
            &format!("/v1/mapping-versions/{vid}/compile"),
            Some(bad),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{v}");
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
    let codes =
        contract().doc["components"]["schemas"]["Problem"]["properties"]["code"]["enum"].clone();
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
    let app = App::new("oas-stale", json!({"workers": 1})).await;
    contractlens_server::worker::spawn(app.t.st.clone());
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

/// Operations the full contract test cannot call, with the reason. The test fails when an
/// entry is not needed any more, so the list stays minimal.
const SKIPPED_SUCCESS: &[(&str, &str, &str)] = &[];
const SKIPPED_PROBLEM: &[(&str, &str, &str)] = &[];

fn uri(template: &str, id: &str) -> String {
    template
        .replace("{id}", id)
        .replace("{n}", "0")
        .replace("{provider}", "github")
}

/// CL-FR-31 / CL-T-30: every operation of schemas/openapi.json answers with at least one
/// success and one problem, each with a declared status, the declared media type and a body
/// that matches its schema.
#[tokio::test(flavor = "multi_thread")]
async fn every_operation_has_a_checked_success_and_problem() {
    let secrets = tmp("oas-all-secrets");
    let mut auth = team_tokens(&["alice", "carol", "mallory"]);
    auth["tokens"][0]["operator"] = json!(true);
    let app = App::new(
        "oas-all",
        json!({"mode": "team", "auth": auth, "webhookSecretsDir": secrets.to_string_lossy()}),
    )
    .await;
    contractlens_server::worker::spawn(app.t.st.clone());
    let ops = contract().operations();
    let (alice, carol) = (Some("alice"), Some("carol"));
    let id = |v: &Value| v["id"].as_str().unwrap().to_string();
    let get =
        async |path: &str, x: &str| app.call_as(alice, "GET", &uri(path, x), path, None).await;
    let post = async |who: Option<&str>, path: &str, x: &str, body: Option<Value>| {
        app.call_as(who, "POST", &uri(path, x), path, body).await
    };

    for p in ["/v1/capabilities", "/v1/toolchains", "/v1/worker-pools"] {
        get(p, "").await;
    }

    // Projects, policy, members, quota and service principals.
    let project = post(alice, "/v1/projects", "", Some(json!({"name": "all"}))).await;
    let pid = id(&project);
    let patch = json!({"allowSelfApproval": false});
    let one = "/v1/projects/{id}";
    app.call_as(alice, "PATCH", &uri(one, &pid), one, Some(patch))
        .await;
    let policy = "/v1/projects/{id}/policy";
    app.call_as(
        alice,
        "PUT",
        &uri(policy, &pid),
        policy,
        Some(json!({"requireSignature": false, "retention": {"evidenceDays": 60, "rawDays": 7, "auditDays": 365}})),
    )
    .await;
    post(
        alice,
        "/v1/projects/{id}/members",
        &pid,
        Some(json!({"principal": "carol", "role": "Admin"})),
    )
    .await;
    let quota = "/v1/projects/{id}/quota";
    app.call_as(
        alice,
        "PUT",
        &uri(quota, &pid),
        quota,
        Some(json!({"maxQueuedJobs": 50})),
    )
    .await;
    let sp = post(
        alice,
        "/v1/projects/{id}/service-principals",
        &pid,
        Some(json!({"name": "ci", "ttlSeconds": 3600})),
    )
    .await;
    for (p, body) in [
        (
            "/v1/service-principals/{id}/rotate",
            Some(json!({"ttlSeconds": 3600})),
        ),
        ("/v1/service-principals/{id}/revoke", None),
    ] {
        post(alice, p, &id(&sp), body).await;
    }

    // Schemas, annotation sets and approved references.
    let entry = INVOICE.replace("Invoice", "Entry");
    let mut schemas = vec![];
    for (name, text) in [("erp", ORDER), ("acc", INVOICE), ("led", entry.as_str())] {
        schemas.push(
            post(
                alice,
                "/v1/projects/{id}/schemas",
                &pid,
                Some(json!({"name": name, "format": "jsonschema", "text": text})),
            )
            .await,
        );
    }
    let (sid, rid) = (id(&schemas[0]["schema"]), id(&schemas[0]["revision"]));
    for text in [ORDER, "{not json"] {
        post(
            alice,
            "/v1/schemas/{id}/validate",
            &sid,
            Some(json!({"format": "jsonschema", "text": text})),
        )
        .await;
    }
    get("/v1/schemas/{id}", &sid).await;
    get("/v1/schemas/{id}/revisions", &sid).await;
    get("/v1/schema-revisions/{id}", &rid).await;
    get("/v1/schema-revisions/{id}/diagnostics", &rid).await;
    let sets = "/v1/schema-revisions/{id}/annotation-sets";
    let fields = json!({"fields": {"Order.id": {"meaning": "order number"}}});
    let set = post(alice, sets, &rid, Some(fields)).await;
    get(sets, &rid).await;
    get("/v1/annotation-sets/{id}", &id(&set)).await;
    post(carol, "/v1/annotation-sets/{id}/approve", &id(&set), None).await;
    post(carol, "/v1/annotation-sets/{id}/revoke", &id(&set), None).await;
    let common = r#"{"$defs":{"Code":{"type":"string"}}}"#;
    let reference = post(
        carol,
        "/v1/projects/{id}/approved-refs",
        &pid,
        Some(
            json!({"uri": "https://schemas.example/common.json", "text": common,
            "sha256": contractlens_core::digest::sha256(common.as_bytes())}),
        ),
    )
    .await;
    get("/v1/approved-refs/{id}", &id(&reference)).await;
    post(
        carol,
        "/v1/approved-refs/{id}/revoke",
        &id(&reference),
        None,
    )
    .await;

    // Mappings: two hops; the first has a second revision.
    let hop = "apiVersion: contractlens.io/v1\nname: invoice-entry\nsource: acc#Invoice\ntarget: led#Entry\nmode: preserve_selected\npreserve: [ref]\nmapping:\n  ref: {op: field, path: ref}\n  state: {op: field, path: state}\n";
    let mut mappings = vec![];
    for text in [ID_ONLY, hop] {
        mappings.push(
            post(
                alice,
                "/v1/projects/{id}/mappings",
                &pid,
                Some(json!({"text": text})),
            )
            .await,
        );
    }
    let mid = id(&mappings[0]["mapping"]);
    get("/v1/mappings/{id}", &mid).await;
    for text in [
        ID_ONLY.to_string(),
        ID_ONLY.replace("path: id", "path: nope"),
    ] {
        post(
            alice,
            "/v1/mappings/{id}/validate",
            &mid,
            Some(json!({"text": text})),
        )
        .await;
    }
    post(
        alice,
        "/v1/mappings/{id}/suggestions",
        &mid,
        Some(json!({"source": "erp#Order", "target": "acc#Invoice"})),
    )
    .await;
    let mut versions = vec![];
    for m in &mappings {
        let body = json!({"revisionId": m["revision"]["id"]});
        let approve = "/v1/mappings/{id}/approve";
        let v = post(carol, approve, &id(&m["mapping"]), Some(body.clone())).await;
        // Approving again answers 200 with the same version.
        let again = post(carol, approve, &id(&m["mapping"]), Some(body)).await;
        assert_eq!(v["id"], again["id"]);
        versions.push(id(&v));
    }
    post(
        alice,
        "/v1/mappings/{id}/revisions",
        &mid,
        Some(json!({"text": LOSSY})),
    )
    .await;
    get("/v1/mappings/{id}/revisions", &mid).await;
    get("/v1/mappings/{id}/versions", &mid).await;
    let vid = versions[0].clone();
    get("/v1/mapping-versions/{id}", &vid).await;
    get("/v1/mapping-versions/{id}/obligations", &vid).await;
    post(
        alice,
        "/v1/mapping-versions/{id}/test",
        &vid,
        Some(
            json!({"fixtures": [{"name": "one", "input": {"id": "1", "status": "new"},
            "expect": {"ok": {"ref": "1", "state": "open"}}}], "samples": 20}),
        ),
    )
    .await;

    // Verification and its evidence.
    let job = post(
        alice,
        "/v1/mapping-versions/{id}/verification-jobs",
        &vid,
        Some(json!({"samples": 20})),
    )
    .await;
    let jid = id(&job);
    let done = app.t.wait_as(alice, &jid).await;
    assert_eq!(done["state"], "succeeded", "{done}");
    for p in ["", "/obligations", "/witnesses"] {
        get(&format!("/v1/verification-jobs/{{id}}{p}"), &jid).await;
    }
    post(
        alice,
        "/v1/verification-jobs/{id}/repairs",
        &jid,
        Some(json!({})),
    )
    .await;
    post(alice, "/v1/verification-jobs/{id}/cancel", &jid, None).await;
    get("/v1/mapping-versions/{id}/jobs", &vid).await;

    // Approval requests; the approved ones authorize an unverified compile and bundle, so the
    // test does not depend on a solver.
    let requests = "/v1/projects/{id}/approval-requests";
    let mut granted = vec![];
    for (action, decide) in [
        ("compile-unverified", "approve"),
        ("bundle-unverified", "approve"),
        ("bundle-unverified", "deny"),
    ] {
        let r = post(
            alice,
            requests,
            &pid,
            Some(json!({"action": action, "targetId": vid, "reason": "contract test"})),
        )
        .await;
        get("/v1/approval-requests/{id}", &id(&r)).await;
        let p = format!("/v1/approval-requests/{{id}}/{decide}");
        post(carol, &p, &id(&r), None).await;
        granted.push(id(&r));
    }
    let cj = post(
        alice,
        "/v1/mapping-versions/{id}/compile",
        &vid,
        Some(
            json!({"targets": ["wasm"], "allowUnverified": true, "approvalRequestId": granted[0]}),
        ),
    )
    .await;
    let cid = id(&cj);
    let done = app.t.wait_as(alice, &cid).await;
    assert_eq!(done["state"], "succeeded", "{done}");
    for p in ["", "/diagnostics", "/artifacts"] {
        get(&format!("/v1/compilation-jobs/{{id}}{p}"), &cid).await;
    }
    post(alice, "/v1/compilation-jobs/{id}/cancel", &cid, None).await;
    let bundle = post(
        alice,
        "/v1/mapping-versions/{id}/bundle",
        &vid,
        Some(json!({"verificationJobId": jid, "allowUnverified": true, "approvalRequestId": granted[1]})),
    )
    .await;
    let bid = id(&bundle);
    get("/v1/mapping-versions/{id}/bundles", &vid).await;
    get("/v1/bundles/{id}", &bid).await;
    let manifest = get("/v1/bundles/{id}/manifest", &bid).await;
    let schema: Value =
        serde_json::from_str(contractlens_compile::bundle::MANIFEST_SCHEMA_V1).unwrap();
    contract().validate(&schema, &manifest).unwrap();
    let v = post(alice, "/v1/bundles/{id}/verify", &bid, Some(json!({}))).await;
    assert_eq!(v["valid"], true, "{v}");

    // Bodies that are not JSON documents: media type and content.
    let h = bearer("alice");
    let h = [("authorization", h.as_str())];
    for (p, x, magic) in [
        ("/v1/bundles/{id}/download", &bid, &b"PK"[..]),
        (
            "/v1/compilation-jobs/{id}/artifacts/{n}",
            &cid,
            &b"\0asm"[..],
        ),
    ] {
        let (s, bytes, _) = app.t.raw("GET", &uri(p, x), None, &h).await;
        assert_eq!(s, StatusCode::OK);
        assert!(bytes.starts_with(magic), "{p}");
    }
    for (p, x) in [
        ("/v1/verification-jobs/{id}/events", &jid),
        ("/v1/compilation-jobs/{id}/events", &cid),
    ] {
        let (s, bytes, _) = app.t.raw("GET", &uri(p, x), None, &h).await;
        assert_eq!(s, StatusCode::OK);
        let text = String::from_utf8(bytes).unwrap();
        let events: Vec<Value> = text
            .lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .map(|d| serde_json::from_str(d).unwrap())
            .collect();
        assert!(events.iter().any(|e| e["type"] == "succeeded"), "{text}");
    }

    // Compositions, drift and webhooks.
    let comp = post(
        alice,
        "/v1/projects/{id}/compositions",
        &pid,
        Some(json!({"name": "chain", "stages": versions})),
    )
    .await;
    let comp_id = id(&comp["composition"]);
    get("/v1/compositions/{id}", &comp_id).await;
    get("/v1/compositions/{id}/obligations", &comp_id).await;
    let next = post(
        alice,
        "/v1/schemas/{id}/revisions",
        &sid,
        Some(json!({"format": "jsonschema", "text": ORDER_NO_VOID})),
    )
    .await;
    let drift = post(
        alice,
        "/v1/projects/{id}/drift-checks",
        &pid,
        Some(json!({"fromRevisionId": rid, "toRevisionId": next["id"]})),
    )
    .await;
    get("/v1/drift-checks/{id}/results", &id(&drift)).await;
    std::fs::create_dir_all(secrets.join(&pid)).unwrap();
    std::fs::write(secrets.join(&pid).join("hook"), "hook-token").unwrap();
    post(
        alice,
        "/v1/projects/{id}/webhooks",
        &pid,
        Some(json!({"provider": "gitlab", "repository": "acme/app", "secretRef": "hook", "auth": "gitlab-token"})),
    )
    .await;
    let (s, v, _) = app
        .t
        .req(
            "POST",
            "/v1/webhooks/gitlab",
            Some(json!({"project": {"path_with_namespace": "acme/app"}})),
            &[
                ("x-gitlab-token", "hook-token"),
                ("x-gitlab-event-uuid", "u-1"),
            ],
        )
        .await;
    assert_eq!(s, StatusCode::ACCEPTED, "{v}");

    // Lists and the export, now that every kind of object exists.
    app.call_as(alice, "GET", "/v1/projects?limit=5", "/v1/projects", None)
        .await;
    for list in [
        "",
        "/policy",
        "/policy/versions",
        "/quota",
        "/service-principals",
        "/schemas",
        "/mappings",
        "/approved-refs",
        "/approval-requests",
        "/jobs",
        "/compositions",
        "/drift-checks",
        "/webhooks",
        "/webhook-events",
        "/audit",
    ] {
        let v = get(&format!("/v1/projects/{{id}}{list}"), &pid).await;
        if let Some(items) = v["items"].as_array() {
            assert!(!items.is_empty(), "an empty {list} page proves nothing");
        }
    }
    for kind in ["verification", "compile", "drift", "bundle_replay"] {
        let jobs = "/v1/projects/{id}/jobs";
        app.call_as(
            alice,
            "GET",
            &format!("{}?kind={kind}&limit=200", uri(jobs, &pid)),
            jobs,
            None,
        )
        .await;
    }
    let export = "/v1/projects/{id}/audit/export";
    let (s, bytes, _) = app.t.raw("GET", &uri(export, &pid), None, &h).await;
    assert_eq!(s, StatusCode::OK);
    let event = json!({"$ref": "#/components/schemas/AuditEvent"});
    for line in String::from_utf8(bytes).unwrap().lines() {
        let v: Value = serde_json::from_str(line).unwrap();
        contract().validate(&event, &v).unwrap();
    }
    post(
        carol,
        "/v1/mapping-versions/{id}/revoke",
        &vid,
        Some(json!({"reason": "contract test"})),
    )
    .await;

    // Retention, legal hold, deletion and maintenance (CL-FR-37).
    let retention = "/v1/projects/{id}/retention";
    get(retention, &pid).await;
    let days = json!({"evidenceDays": 60, "rawDays": 7, "auditDays": 365});
    app.call_as(alice, "PUT", &uri(retention, &pid), retention, Some(days))
        .await;
    for hold in [true, false] {
        post(
            alice,
            "/v1/projects/{id}/legal-hold",
            &pid,
            Some(json!({"hold": hold, "reason": "contract test"})),
        )
        .await;
    }
    post(
        alice,
        "/v1/maintenance/run",
        "",
        Some(json!({"dryRun": true})),
    )
    .await;
    let delete = async |path: &str, x: &str, query: &str| {
        let u = format!("{}{query}", uri(path, x));
        app.call_as(alice, "DELETE", &u, path, None).await
    };
    delete("/v1/bundles/{id}", &bid, "").await;
    delete(
        "/v1/schemas/{id}",
        &id(&schemas[2]["schema"]),
        "?cascade=true",
    )
    .await;
    let spare = post(alice, "/v1/projects", "", Some(json!({"name": "spare"}))).await;
    delete("/v1/projects/{id}", &id(&spare), "").await;

    // Problems. Every operation refuses a request without credentials, an object that does
    // not exist (404, the same as one the caller may not see) and an unknown body member.
    for (m, p) in &ops {
        let body = contract()
            .request_schema(m, p)
            .map(|_| json!({"noSuchMember": 1}));
        let (s, v) = app.t.as_(None, m, &uri(p, &pid), body.clone()).await;
        let want = if p.starts_with("/v1/webhooks/") {
            (StatusCode::FORBIDDEN, "POLICY_DENIED") // signed deliveries, no bearer token
        } else {
            (StatusCode::UNAUTHORIZED, "UNAUTHENTICATED")
        };
        assert_eq!((s, v["code"].as_str().unwrap()), want, "{m} {p}: {v}");
        if p.contains("{id}") {
            let (s, v) = app
                .t
                .as_(alice, m, &uri(p, "none_00000000000000000000"), body.clone())
                .await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{m} {p}: {v}");
            assert_eq!(v["code"], "NOT_FOUND", "{m} {p}");
            // A non-member learns nothing from the project either.
            let (s, v) = app.t.as_(Some("mallory"), m, &uri(p, &pid), body).await;
            assert_eq!(s, StatusCode::NOT_FOUND, "{m} {p} as a stranger: {v}");
        }
    }

    let seen = app.t.seen.lock().unwrap().clone();
    let unmet = |success: bool, skipped: &[(&str, &str, &str)]| {
        let missing: BTreeSet<(String, String)> = ops
            .iter()
            .filter(|(m, p)| {
                !seen.contains(&Checked {
                    method: m.clone(),
                    path: p.clone(),
                    success,
                })
            })
            .cloned()
            .collect();
        let listed: BTreeSet<(String, String)> = skipped
            .iter()
            .map(|(m, p, why)| {
                assert!(why.len() > 20, "{m} {p}: a skip needs a reason");
                (m.to_string(), p.to_string())
            })
            .collect();
        assert_eq!(
            missing, listed,
            "operations without a checked response (success: {success}) must equal the skip list"
        );
    };
    unmet(true, SKIPPED_SUCCESS);
    unmet(false, SKIPPED_PROBLEM);
}

/// §17.1: errors made by the router and the extractors are problem documents too.
#[tokio::test(flavor = "multi_thread")]
async fn router_and_extractor_errors_are_problems() {
    let t = app_idle("oas-router", json!({})).await;
    let p = t
        .ok("POST", "/v1/projects", Some(json!({"name": "x"})))
        .await;
    let jobs = format!("/v1/projects/{}/jobs", p["id"].as_str().unwrap());
    for (method, uri, status, code) in [
        ("GET", "/v1/no-such-resource", 404, "NOT_FOUND"),
        ("PATCH", "/v1/capabilities", 405, "INVALID_INPUT"),
        ("GET", "/v1/projects?limit=many", 400, "INVALID_INPUT"),
        ("GET", "/v1/projects?cursor=%21", 422, "INVALID_INPUT"),
        ("GET", &format!("{jobs}?kind=other"), 422, "INVALID_INPUT"),
    ] {
        let (s, v, h) = t.req(method, uri, None, &[]).await;
        assert_eq!(
            (s.as_u16(), v["code"].as_str()),
            (status, Some(code)),
            "{uri}: {v}"
        );
        assert!(!v["requestId"].as_str().unwrap().is_empty());
        if status == 405 {
            assert!(h.contains_key("allow"), "405 names the allowed methods");
        }
    }
    // A body above the server's limit: the limit layer answers in plain text.
    let app = t
        .app
        .clone()
        .layer(axum::extract::DefaultBodyLimit::max(16));
    let r = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/projects")
                .header("content-type", "application/json")
                .body(Body::from(json!({"name": "a".repeat(64)}).to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::PAYLOAD_TOO_LARGE);
    let v: Value =
        serde_json::from_slice(&r.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(v["code"], "RESOURCE_LIMIT", "{v}");
}
