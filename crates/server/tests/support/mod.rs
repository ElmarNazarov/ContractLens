//! Shared harness of the server integration tests (an in-process router over a temporary
//! data directory, called without a network).
#![allow(dead_code)]
pub mod contract;

use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use contractlens_server::{api, auth, state};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

pub const ORDER: &str = r#"{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}"#;
/// ORDER without the `void` status (a breaking change for mappings that read `status`).
pub const ORDER_NO_VOID: &str = r#"{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid"]}}}"#;
pub const INVOICE: &str = r#"{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}"#;
pub const LOSSY: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, status]\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";
/// LOSSY with the collision of `paid` and `void` approved as an equivalence (a weakening).
pub const FIXED: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, {path: status, equiv: [[paid, void]]}]\nlossPolicy: {reviewer: finance}\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";
/// Preserves only `id`: verified (nothing else is promised).
pub const ID_ONLY: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id]\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";

pub struct T {
    pub app: axum::Router,
    pub st: state::St,
    pub dir: std::path::PathBuf,
    /// Operations answered so far, with success and with a problem.
    pub seen: std::sync::Mutex<std::collections::BTreeSet<contract::Checked>>,
}

pub fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cl-api-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub async fn app(name: &str, extra: Value) -> T {
    let t = app_idle(name, extra).await;
    contractlens_server::worker::spawn(t.st.clone());
    t
}

/// An app whose jobs stay queued until a worker is spawned explicitly.
pub async fn app_idle(name: &str, extra: Value) -> T {
    app_idle_in(tmp(name), extra).await
}

pub async fn app_idle_in(d: std::path::PathBuf, extra: Value) -> T {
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
        dir: d,
        seen: Default::default(),
    }
}

pub fn team_tokens(names: &[&str]) -> Value {
    json!({"tokens": names.iter().map(|n| json!({"sha256": auth::token_hash(&format!("{n}-token")), "principal": n})).collect::<Vec<_>>()})
}

/// A team-mode app with one bearer token per name (`<name>-token`).
pub async fn team(name: &str, names: &[&str], extra: Value) -> T {
    let mut cfg = json!({"mode": "team", "auth": team_tokens(names)});
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    app(name, cfg).await
}

pub fn bearer(n: &str) -> String {
    format!("Bearer {n}-token")
}

impl T {
    pub async fn raw(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Vec<u8>, HeaderMap) {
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
        // Every response of every test is checked against the published contract (SD-04).
        let path = uri.split('?').next().unwrap();
        if path.starts_with("/v1/") && path != "/v1/openapi.json" {
            let media = h
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let checked = contract::contract()
                .response(method, path, status.as_u16(), media, &bytes)
                .unwrap_or_else(|e| panic!("response breaks schemas/openapi.json: {e}"));
            if let Some(c) = checked {
                self.seen.lock().unwrap().insert(c);
            }
        }
        (status, bytes.to_vec(), h)
    }

    pub async fn req(
        &self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        headers: &[(&str, &str)],
    ) -> (StatusCode, Value, HeaderMap) {
        let (s, bytes, h) = self.raw(method, uri, body, headers).await;
        let v = serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&bytes).to_string()}));
        (s, v, h)
    }

    /// A request as `who` (team mode; None: no credentials, the local user in personal mode).
    pub async fn as_(
        &self,
        who: Option<&str>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let auth = who.map(bearer);
        let h: Vec<(&str, &str)> = auth
            .as_deref()
            .map(|a| vec![("authorization", a)])
            .unwrap_or_default();
        let (s, v, _) = self.req(method, uri, body, &h).await;
        (s, v)
    }

    /// A successful request as `who`.
    pub async fn ok_as(
        &self,
        who: Option<&str>,
        method: &str,
        uri: &str,
        body: Option<Value>,
    ) -> Value {
        let (s, v) = self.as_(who, method, uri, body).await;
        assert!(s.is_success(), "{who:?} {method} {uri}: {s} {v}");
        v
    }

    pub async fn ok(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        self.ok_as(None, method, uri, body).await
    }

    pub async fn wait_as(&self, who: Option<&str>, job: &str) -> Value {
        for _ in 0..1200 {
            let j = self
                .ok_as(who, "GET", &format!("/v1/verification-jobs/{job}"), None)
                .await;
            if ["succeeded", "failed", "cancelled"].contains(&j["state"].as_str().unwrap()) {
                return j;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("job {job} did not finish");
    }

    pub async fn wait(&self, job: &str) -> Value {
        self.wait_as(None, job).await
    }
}

/// A project (as `who`) with schemas erp (ORDER) and acc (INVOICE) and a mapping with
/// revision text `mapping`. Returns (project id, mapping id, first revision id).
pub async fn setup_as(
    t: &T,
    who: Option<&str>,
    project: Value,
    mapping: &str,
) -> (String, String, String) {
    let p = t.ok_as(who, "POST", "/v1/projects", Some(project)).await;
    let pid = p["id"].as_str().unwrap().to_string();
    for (n, text) in [("erp", ORDER), ("acc", INVOICE)] {
        t.ok_as(
            who,
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": n, "format": "jsonschema", "text": text})),
        )
        .await;
    }
    let m = t
        .ok_as(
            who,
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": mapping})),
        )
        .await;
    (
        pid,
        m["mapping"]["id"].as_str().unwrap().to_string(),
        m["revision"]["id"].as_str().unwrap().to_string(),
    )
}

pub async fn add_member(t: &T, owner: &str, pid: &str, principal: &str, role: Option<&str>) {
    t.ok_as(
        Some(owner),
        "POST",
        &format!("/v1/projects/{pid}/members"),
        Some(json!({"principal": principal, "role": role})),
    )
    .await;
}

/// Run a verification job of `vid` as `who` and wait for it.
pub async fn verify_as(t: &T, who: Option<&str>, vid: &str) -> Value {
    let j = t
        .ok_as(
            who,
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            Some(json!({"samples": 50})),
        )
        .await;
    t.wait_as(who, j["id"].as_str().unwrap()).await
}

/// The schema revision id of schema `name` in project `pid` (latest).
pub async fn schema_revision(t: &T, who: Option<&str>, pid: &str, name: &str) -> String {
    let l = t
        .ok_as(who, "GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    l["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap()["latestRevisionId"]
        .as_str()
        .unwrap()
        .to_string()
}

/// The audit actions of a project, oldest first, from the NDJSON export.
pub async fn audit_export(t: &T, who: Option<&str>, pid: &str) -> Vec<Value> {
    let auth = who.map(bearer);
    let h: Vec<(&str, &str)> = auth
        .as_deref()
        .map(|a| vec![("authorization", a)])
        .unwrap_or_default();
    let (s, bytes, _) = t
        .raw("GET", &format!("/v1/projects/{pid}/audit/export"), None, &h)
        .await;
    assert_eq!(s, StatusCode::OK);
    String::from_utf8(bytes)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}
