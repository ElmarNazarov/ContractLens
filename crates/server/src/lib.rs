//! ContractLens REST API server library (router, state, auth, store, worker).
pub mod ai;
pub mod api;
pub mod api_annotations;
pub mod api_artifacts;
pub mod api_lists;
pub mod api_policy;
pub mod api_provenance;
pub mod auth;
pub mod cas;
pub mod db;
pub mod lifecycle;
pub mod metrics;
pub mod migrate;
pub mod outbox;
pub mod plugins;
pub mod problem;
pub mod quota;
pub mod retention;
pub mod state;
pub mod telemetry;
pub mod worker;

use axum::http::HeaderValue;

/// Request ids, security headers and a no-store cache policy for every response.
pub async fn middleware(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let rid = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 64 && v.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .map(String::from)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let mut resp = problem::REQUEST_ID.scope(rid.clone(), next.run(req)).await;
    let h = resp.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&rid) {
        h.insert("x-request-id", v);
    }
    h.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    h.insert("cache-control", HeaderValue::from_static("no-store"));
    h.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    resp
}
