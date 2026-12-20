//! Shared harness of the server integration tests.
//!
//! Backend selection: the file store by default. With `CONTRACTLENS_TEST_BACKEND=postgres`
//! and `CONTRACTLENS_TEST_DATABASE_URL` set, every app gets a fresh PostgreSQL schema of its
//! own (tests assert exact list contents, so they must not share `cl_objects`), and an app
//! reopened over the same data directory reuses that schema.
#![allow(dead_code)]
use axum::body::Body;
use axum::http::{Request, StatusCode};
use contractlens_server::{api, auth, state};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

pub const ORDER: &str = r#"{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}"#;
pub const INVOICE: &str = r#"{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}"#;
pub const LOSSY: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, status]\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";
pub const FIXED: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, {path: status, equiv: [[paid, void]]}]\nlossPolicy: {reviewer: finance}\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";

pub struct T {
    pub app: axum::Router,
    pub st: state::St,
    pub dir: std::path::PathBuf,
}

pub fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cl-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The PostgreSQL URL of the test database, if one is configured.
pub fn pg_url() -> Option<String> {
    std::env::var("CONTRACTLENS_TEST_DATABASE_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
}

/// Whether the whole suite runs on PostgreSQL.
pub fn pg_suite() -> bool {
    pg_url().is_some() && std::env::var("CONTRACTLENS_TEST_BACKEND").is_ok_and(|b| b == "postgres")
}

/// A URL of the test database whose connections use a fresh schema (`search_path`).
#[cfg(feature = "postgres")]
pub async fn fresh_schema_url(base: &str) -> String {
    let schema = format!("t_{}", uuid::Uuid::new_v4().simple());
    schema_url(base, &schema).await
}

#[cfg(feature = "postgres")]
async fn schema_url(base: &str, schema: &str) -> String {
    use sqlx::Connection;
    let mut c = sqlx::PgConnection::connect(base)
        .await
        .expect("test database");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE SCHEMA IF NOT EXISTS \"{schema}\""
    )))
    .execute(&mut c)
    .await
    .unwrap();
    let _ = c.close().await;
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}options%5Bsearch_path%5D={schema}")
}

/// The database URL an app over `dir` uses in the PostgreSQL suite: one schema per data
/// directory, kept across reopenings.
#[cfg(feature = "postgres")]
pub async fn pg_dir_url(dir: &std::path::Path) -> Option<String> {
    if !pg_suite() {
        return None;
    }
    let base = pg_url()?;
    let marker = dir.join("pg-schema");
    let schema = match std::fs::read_to_string(&marker) {
        Ok(s) => s.trim().to_string(),
        Err(_) => {
            let s = format!("t_{}", uuid::Uuid::new_v4().simple());
            std::fs::write(&marker, &s).unwrap();
            s
        }
    };
    Some(schema_url(&base, &schema).await)
}

#[cfg(not(feature = "postgres"))]
pub async fn pg_dir_url(_dir: &std::path::Path) -> Option<String> {
    None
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

/// An idle app over an existing data directory.
pub async fn app_idle_in(d: std::path::PathBuf, extra: Value) -> T {
    let mut cfg = json!({"dataDir": d.to_string_lossy(), "workers": 2});
    if let Some(u) = pg_dir_url(&d).await {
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
        dir: d,
    }
}

impl T {
    pub async fn req(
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
    pub async fn ok(&self, method: &str, uri: &str, body: Option<Value>) -> Value {
        let (s, v, _) = self.req(method, uri, body, &[]).await;
        assert!(s.is_success(), "{method} {uri}: {s} {v}");
        v
    }
    pub async fn wait(&self, job: &str) -> Value {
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

/// A project with schemas `erp` and `acc` and the lossy mapping; (project id, mapping id).
pub async fn setup(t: &T) -> (String, String) {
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

/// Approve the latest revision of a mapping; returns the mapping version id.
pub async fn approve_latest(t: &T, mid: &str) -> String {
    let m = t.ok("GET", &format!("/v1/mappings/{mid}"), None).await;
    let ver = t
        .ok(
            "POST",
            &format!("/v1/mappings/{mid}/approve"),
            Some(json!({"revisionId": m["latestRevisionId"]})),
        )
        .await;
    ver["id"].as_str().unwrap().to_string()
}

/// Add the fixed revision, approve it and verify it: (version id, verification job).
pub async fn verified_version(t: &T, mid: &str) -> (String, Value) {
    t.ok(
        "POST",
        &format!("/v1/mappings/{mid}/revisions"),
        Some(json!({"text": FIXED})),
    )
    .await;
    let vid = approve_latest(t, mid).await;
    let job = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            None,
        )
        .await;
    let j = t.wait(job["id"].as_str().unwrap()).await;
    assert_eq!(j["result"]["verdict"], "verified", "{j}");
    (vid, j)
}

pub fn team_tokens(names: &[&str]) -> Value {
    json!({"tokens": names.iter().map(|n| json!({"sha256": auth::token_hash(&format!("{n}-token")), "principal": n})).collect::<Vec<_>>()})
}

pub fn bearer(n: &str) -> String {
    format!("Bearer {n}-token")
}
