//! Structured logs and traces (§17.3 "logs structured OTel trace and correlation ID ... no
//! raw sensitive payload or unbounded labels").
//!
//! Every log line is a JSON object (team mode default) carrying the request id returned to
//! the client and a W3C trace context (taken from an incoming `traceparent` header or
//! generated). Jobs keep the trace of the request that queued them, so worker log lines and
//! spans join the same trace. Spans can be exported to an OpenTelemetry collector over
//! OTLP/HTTP (JSON encoding) when `telemetry.otlpEndpoint` is set; nothing is sent otherwise.
//!
//! What is never logged or exported: request or response bodies, schema text, mapping text,
//! sample values, witnesses, tokens and secrets. Error strings pass through [`redact`] first.
use axum::extract::{MatchedPath, Request};
use axum::middleware::Next;
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::OnceLock;
use tracing::Instrument;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TelemetryConfig {
    /// `json` (default in team mode) or `text` (default in personal mode).
    #[serde(default)]
    pub log_format: Option<String>,
    /// Log filter in `tracing` env-filter syntax (default `info`).
    #[serde(default)]
    pub log_level: Option<String>,
    /// OpenTelemetry collector base URL; spans are POSTed to `<url>/v1/traces` (OTLP/HTTP JSON).
    #[serde(default)]
    pub otlp_endpoint: Option<String>,
    /// Separate unauthenticated listener for `GET /metrics` (e.g. `0.0.0.0:9464`), for an
    /// in-cluster scraper; the API port serves `/metrics` to operators only.
    #[serde(default)]
    pub metrics_bind: Option<String>,
    /// Directory of `*.prom` files (node-exporter textfile format) whose backup metrics are
    /// appended to `/metrics` (written by `scripts/backup.sh`).
    #[serde(default)]
    pub metrics_textfile_dir: Option<String>,
}

/// Install the global log subscriber (once per process; later calls are ignored).
pub fn init(cfg: &TelemetryConfig, mode: &str) {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_new(cfg.log_level.as_deref().unwrap_or("info"))
        .unwrap_or_else(|_| EnvFilter::new("info"));
    let json = match cfg.log_format.as_deref() {
        Some("json") => true,
        Some("text") => false,
        _ => mode == "team",
    };
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(false);
    let _ = if json {
        builder
            .json()
            .flatten_event(true)
            .with_current_span(true)
            .with_span_list(false)
            .try_init()
    } else {
        builder.compact().with_ansi(false).try_init()
    };
    if let Some(url) = &cfg.otlp_endpoint {
        start_exporter(url.trim_end_matches('/').to_string());
    }
}

/// Make an error string safe to log: credentials in URLs and quoted fragments (which can
/// hold user data echoed by a parser or the database) are removed, and length is capped.
pub fn redact(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(600));
    let mut rest = s;
    // URL userinfo: scheme://user:secret@host -> scheme://***@host
    while let Some(i) = rest.find("://") {
        let (head, tail) = rest.split_at(i + 3);
        out.push_str(head);
        let end = tail
            .find(|c: char| c.is_whitespace() || c == '/' || c == '"' || c == '\'')
            .unwrap_or(tail.len());
        match tail[..end].rfind('@') {
            Some(at) => {
                out.push_str("***");
                rest = &tail[at..];
            }
            None => rest = tail,
        }
    }
    out.push_str(rest);
    // Quoted fragments.
    let mut cleaned = String::with_capacity(out.len());
    let mut open: Option<char> = None;
    for c in out.chars() {
        match open {
            Some(q) if c == q => {
                cleaned.push('…');
                cleaned.push(c);
                open = None;
            }
            Some(_) => {}
            None if c == '"' || c == '`' => {
                cleaned.push(c);
                open = Some(c);
            }
            None => cleaned.push(c),
        }
    }
    if open.is_some() {
        cleaned.push('…');
    }
    if cleaned.chars().count() > 500 {
        cleaned = cleaned.chars().take(500).collect::<String>() + "…";
    }
    cleaned
}

/// A W3C trace context.
#[derive(Clone, Debug)]
pub struct Trace {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
}

fn hex_id(len: usize) -> String {
    let mut s = uuid::Uuid::new_v4().simple().to_string();
    s.truncate(len);
    s
}

fn valid_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit()) && s.bytes().any(|b| b != b'0')
}

/// Parse `traceparent` (`00-<32 hex trace id>-<16 hex parent span id>-<flags>`).
pub fn parse_traceparent(v: &str) -> Option<(String, String)> {
    let p: Vec<&str> = v.trim().split('-').collect();
    if p.len() < 4 || p[0].len() != 2 || p[0] == "ff" {
        return None;
    }
    (valid_hex(p[1], 32) && valid_hex(p[2], 16))
        .then(|| (p[1].to_ascii_lowercase(), p[2].to_ascii_lowercase()))
}

impl Trace {
    /// A new span, child of `parent` (`traceparent` text) when it is valid.
    pub fn child_of(parent: Option<&str>) -> Trace {
        match parent.and_then(parse_traceparent) {
            Some((t, p)) => Trace {
                trace_id: t,
                span_id: hex_id(16),
                parent_span_id: Some(p),
            },
            None => Trace {
                trace_id: hex_id(32),
                span_id: hex_id(16),
                parent_span_id: None,
            },
        }
    }

    pub fn traceparent(&self) -> String {
        format!("00-{}-{}-01", self.trace_id, self.span_id)
    }
}

tokio::task_local! {
    static TRACE: Trace;
}

/// `traceparent` of the request being served (None outside a request).
pub fn current_traceparent() -> Option<String> {
    TRACE.try_with(|t| t.traceparent()).ok()
}

/// One finished span for the exporter. Attributes hold bounded identifiers only.
#[derive(Debug)]
pub struct SpanRecord {
    pub trace: Trace,
    pub name: String,
    /// OTLP span kind: 1 internal, 2 server.
    pub kind: u8,
    pub start_ns: u128,
    pub end_ns: u128,
    pub error: bool,
    pub attributes: Vec<(&'static str, String)>,
}

fn now_ns() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

static EXPORTER: OnceLock<tokio::sync::mpsc::Sender<SpanRecord>> = OnceLock::new();

/// Queue a span for export (dropped when no exporter runs or its queue is full).
pub fn export(span: SpanRecord) {
    if let Some(tx) = EXPORTER.get() {
        let _ = tx.try_send(span);
    }
}

/// OTLP/HTTP JSON body for a batch of spans.
pub fn otlp_body(spans: &[SpanRecord]) -> Value {
    let attr = |k: &str, v: &str| json!({"key": k, "value": {"stringValue": v}});
    json!({"resourceSpans": [{
        "resource": {"attributes": [attr("service.name", "contractlens-server"), attr("service.version", contractlens_core::COMPILER_VERSION)]},
        "scopeSpans": [{"scope": {"name": "contractlens"}, "spans": spans.iter().map(|s| {
            let mut o = json!({
                "traceId": s.trace.trace_id, "spanId": s.trace.span_id, "name": s.name, "kind": s.kind,
                "startTimeUnixNano": s.start_ns.to_string(), "endTimeUnixNano": s.end_ns.to_string(),
                "attributes": s.attributes.iter().map(|(k, v)| attr(k, v)).collect::<Vec<_>>(),
                "status": {"code": if s.error { 2 } else { 1 }},
            });
            if let Some(p) = &s.trace.parent_span_id {
                o["parentSpanId"] = json!(p);
            }
            o
        }).collect::<Vec<_>>()}]
    }]})
}

fn start_exporter(base: String) {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<SpanRecord>(4096);
    if EXPORTER.set(tx).is_err() {
        return;
    }
    tokio::spawn(async move {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .unwrap_or_default();
        let url = format!("{base}/v1/traces");
        let mut failures = 0u64;
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            let deadline = tokio::time::sleep(std::time::Duration::from_millis(500));
            tokio::pin!(deadline);
            while batch.len() < 512 {
                tokio::select! {
                    s = rx.recv() => match s { Some(s) => batch.push(s), None => break },
                    _ = &mut deadline => break,
                }
            }
            let ok = http
                .post(&url)
                .json(&otlp_body(&batch))
                .send()
                .await
                .is_ok_and(|r| r.status().is_success());
            if !ok {
                failures += 1;
                if failures.is_power_of_two() {
                    tracing::warn!(failures, "OTLP export failed; spans dropped");
                }
            }
        }
    });
}

/// The project id of a `/v1/projects/{id}...` request (other routes name other objects).
fn project_of<'a>(route: &str, path: &'a str) -> Option<&'a str> {
    if !route.starts_with("/v1/projects/{id}") {
        return None;
    }
    path.split('/')
        .nth(3)
        .filter(|p| p.len() <= 64 && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
}

fn quiet(route: &str) -> bool {
    matches!(route, "/health" | "/ready" | "/metrics")
}

/// Per-request span: request id, trace context, route template, method, status, duration.
/// Installed inside [`crate::middleware`] (which assigns the request id).
pub async fn http_layer(req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "unmatched".into());
    let method = req.method().as_str().to_string();
    let trace = Trace::child_of(
        req.headers()
            .get("traceparent")
            .and_then(|v| v.to_str().ok()),
    );
    let rid = crate::problem::request_id();
    let span = tracing::info_span!(
        "request",
        request_id = %rid,
        trace_id = %trace.trace_id,
        span_id = %trace.span_id,
        project_id = tracing::field::Empty,
    );
    if let Some(pid) = project_of(&route, req.uri().path()) {
        span.record("project_id", pid);
    }
    let start_ns = now_ns();
    let started = std::time::Instant::now();
    let mut resp = TRACE
        .scope(trace.clone(), next.run(req).instrument(span.clone()))
        .await;
    let status = resp.status().as_u16();
    let ms = started.elapsed().as_millis() as u64;
    span.in_scope(|| {
        if quiet(&route) {
            tracing::debug!(method = %method, route = %route, status, duration_ms = ms, "request");
        } else if status >= 500 {
            tracing::error!(method = %method, route = %route, status, duration_ms = ms, "request");
        } else {
            tracing::info!(method = %method, route = %route, status, duration_ms = ms, "request");
        }
    });
    if let Ok(v) = axum::http::HeaderValue::from_str(&trace.traceparent()) {
        resp.headers_mut().insert("traceparent", v);
    }
    if !quiet(&route) {
        export(SpanRecord {
            name: format!("{method} {route}"),
            kind: 2,
            start_ns,
            end_ns: now_ns(),
            error: status >= 500,
            attributes: vec![
                ("http.request.method", method),
                ("http.route", route),
                ("http.response.status_code", status.to_string()),
                ("contractlens.request_id", rid),
            ],
            trace,
        });
    }
    resp
}

/// The trace of a job: a child of the request that queued it (its stored `traceparent`).
pub fn job_trace(job: &Value) -> Trace {
    Trace::child_of(job["traceparent"].as_str())
}

/// Export a finished job span.
pub fn job_span(trace: Trace, job: &Value, outcome: &str, start_ns: u128) {
    export(SpanRecord {
        name: format!(
            "job {}",
            crate::metrics::one_of(
                job["kind"].as_str().unwrap_or(""),
                crate::metrics::JOB_KINDS
            )
        ),
        kind: 1,
        start_ns,
        end_ns: now_ns(),
        error: outcome == "failed",
        attributes: vec![
            (
                "contractlens.job_id",
                job["id"].as_str().unwrap_or("").to_string(),
            ),
            (
                "contractlens.project_id",
                job["projectId"].as_str().unwrap_or("").to_string(),
            ),
            ("contractlens.job.outcome", outcome.to_string()),
            ("contractlens.job.attempt", job["attempts"].to_string()),
        ],
        trace,
    });
}

/// Nanoseconds since the Unix epoch (span start times).
pub fn span_start() -> u128 {
    now_ns()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_strips_credentials_and_quoted_values() {
        assert_eq!(
            redact("postgres: connect postgres://cl:hunter2@db:5432/x failed"),
            "postgres: connect postgres://***@db:5432/x failed"
        );
        assert_eq!(
            redact("invalid type: string \"CANARY-123\", expected u64"),
            "invalid type: string \"…\", expected u64"
        );
        assert_eq!(redact("unknown field `secret`"), "unknown field `…`");
        assert_eq!(redact("no quotes here"), "no quotes here");
        assert_eq!(redact("http://host/path"), "http://host/path");
        assert!(redact(&"x".repeat(2000)).chars().count() <= 501);
    }

    #[test]
    fn project_ids_come_from_project_routes_only() {
        assert_eq!(
            project_of("/v1/projects/{id}/schemas", "/v1/projects/prj_abc/schemas"),
            Some("prj_abc")
        );
        assert_eq!(project_of("/v1/mappings/{id}", "/v1/mappings/map_x"), None);
        assert_eq!(project_of("/v1/projects/{id}", "/v1/projects/a%2Fb"), None);
    }

    #[test]
    fn traceparent_is_parsed_and_propagated() {
        let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
        let t = Trace::child_of(Some(tp));
        assert_eq!(t.trace_id, "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(t.parent_span_id.as_deref(), Some("00f067aa0ba902b7"));
        assert_ne!(t.span_id, "00f067aa0ba902b7");
        assert!(
            parse_traceparent("00-00000000000000000000000000000000-00f067aa0ba902b7-01").is_none()
        );
        assert!(parse_traceparent("garbage").is_none());
        let fresh = Trace::child_of(None);
        assert!(valid_hex(&fresh.trace_id, 32) && valid_hex(&fresh.span_id, 16));
        let body = otlp_body(&[SpanRecord {
            trace: t,
            name: "GET /v1/projects/{id}".into(),
            kind: 2,
            start_ns: 1,
            end_ns: 2,
            error: false,
            attributes: vec![("http.route", "/v1/projects/{id}".into())],
        }]);
        let span = &body["resourceSpans"][0]["scopeSpans"][0]["spans"][0];
        assert_eq!(span["traceId"], "4bf92f3577b34da6a3ce929d0e0e4736");
        assert_eq!(span["parentSpanId"], "00f067aa0ba902b7");
        assert_eq!(span["startTimeUnixNano"], "1");
    }
}
