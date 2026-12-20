//! Prometheus metrics (§17.3 "counters, durations, queue depth, cancellations, artifact
//! bytes ... verdict rates"; §11 "no schema secrets/sample values in metrics/traces").
//!
//! The metric names are a contract with the dashboards and alert rules (see
//! docs/operations/metrics.md). Every label takes values from a fixed set, so series stay
//! bounded: no ids, project names, schema text or sample values ever become a label, and
//! any family is capped at [`MAX_SERIES`] series (the rest fold into `other`).
//!
//! Counters and histograms are per process. Job and queue gauges are read from the metadata
//! store at scrape time, so every API replica reports the same instance-wide figures.
use crate::state::St;
use axum::extract::{MatchedPath, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::{LazyLock, Mutex};

/// Upper bound of series per metric family.
pub const MAX_SERIES: usize = 512;

const HTTP_BUCKETS: &[f64] = &[
    0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0,
];
const JOB_BUCKETS: &[f64] = &[
    0.1, 0.5, 1.0, 5.0, 10.0, 30.0, 60.0, 300.0, 900.0, 1800.0, 3600.0,
];
const SOLVER_BUCKETS: &[f64] = &[0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 10.0, 30.0, 60.0, 300.0];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Counter,
    Histogram(&'static [f64]),
}

struct Family {
    help: &'static str,
    kind: Kind,
    /// Rendered label set (`a="x",b="y"`) -> value (counter/gauge) or histogram state.
    series: BTreeMap<String, Series>,
}

#[derive(Clone)]
enum Series {
    Value(f64),
    Hist {
        buckets: Vec<u64>,
        sum: f64,
        count: u64,
    },
}

/// The process-wide registry.
pub struct Registry {
    families: Mutex<BTreeMap<&'static str, Family>>,
}

const FAMILIES: &[(&str, &str, Kind)] = &[
    (
        "contractlens_http_requests_total",
        "HTTP requests by route template, method and status code",
        Kind::Counter,
    ),
    (
        "contractlens_http_request_duration_seconds",
        "HTTP request latency by route template",
        Kind::Histogram(HTTP_BUCKETS),
    ),
    (
        "contractlens_job_duration_seconds",
        "Wall-clock duration of job runs by kind and outcome",
        Kind::Histogram(JOB_BUCKETS),
    ),
    (
        "contractlens_obligations_total",
        "Proof obligations decided, by status",
        Kind::Counter,
    ),
    (
        "contractlens_solver_duration_seconds",
        "Time spent per proof obligation (solver and witness replay)",
        Kind::Histogram(SOLVER_BUCKETS),
    ),
    (
        "contractlens_solver_timeouts_total",
        "Obligations left UNKNOWN because the solver hit its time limit",
        Kind::Counter,
    ),
    (
        "contractlens_witnesses_total",
        "Counterexample witnesses, by whether the reference interpreter replayed them",
        Kind::Counter,
    ),
    (
        "contractlens_lease_expired_total",
        "Jobs reclaimed after their worker's lease expired",
        Kind::Counter,
    ),
    (
        "contractlens_stale_results_total",
        "Verification results invalidated by drift checks",
        Kind::Counter,
    ),
    (
        "contractlens_artifact_bytes_total",
        "Bytes of compiled artifacts stored, by target",
        Kind::Counter,
    ),
    (
        "contractlens_provider_calls_total",
        "Calls to the model provider (AI worker), by outcome",
        Kind::Counter,
    ),
    (
        "contractlens_retention_purged_total",
        "Objects removed by retention, by class",
        Kind::Counter,
    ),
    (
        "contractlens_jobs_released_total",
        "Running jobs handed back to the queue by a draining worker",
        Kind::Counter,
    ),
    (
        "contractlens_quota_rejections_total",
        "Requests refused by a quota, by quota",
        Kind::Counter,
    ),
    (
        "contractlens_webhook_rejections_total",
        "Webhook deliveries refused, by reason",
        Kind::Counter,
    ),
];

pub static REGISTRY: LazyLock<Registry> = LazyLock::new(|| Registry {
    families: Mutex::new(
        FAMILIES
            .iter()
            .map(|(n, h, k)| {
                (
                    *n,
                    Family {
                        help: h,
                        kind: *k,
                        series: BTreeMap::new(),
                    },
                )
            })
            .collect(),
    ),
});

/// A label value restricted to `allowed` (anything else is `other`).
pub fn one_of(v: &str, allowed: &[&'static str]) -> &'static str {
    allowed
        .iter()
        .find(|a| **a == v)
        .copied()
        .unwrap_or("other")
}

fn render_labels(labels: &[(&str, &str)]) -> String {
    let mut s = String::new();
    for (i, (k, v)) in labels.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        // Label values are bounded identifiers; escape defensively anyway.
        let v: String = v
            .chars()
            .take(96)
            .map(|c| match c {
                '"' | '\\' | '\n' => '_',
                c => c,
            })
            .collect();
        let _ = write!(s, "{k}=\"{v}\"");
    }
    s
}

impl Registry {
    fn with_series(&self, name: &str, labels: &[(&str, &str)], f: impl FnOnce(Kind, &mut Series)) {
        let Ok(mut fams) = self.families.lock() else {
            return;
        };
        let Some(fam) = fams.get_mut(name) else {
            return;
        };
        let mut key = render_labels(labels);
        if !fam.series.contains_key(&key) && fam.series.len() >= MAX_SERIES {
            let folded: Vec<(&str, &str)> = labels.iter().map(|(k, _)| (*k, "other")).collect();
            key = render_labels(&folded);
        }
        let kind = fam.kind;
        let s = fam.series.entry(key).or_insert_with(|| match kind {
            Kind::Histogram(b) => Series::Hist {
                buckets: vec![0; b.len()],
                sum: 0.0,
                count: 0,
            },
            Kind::Counter => Series::Value(0.0),
        });
        f(kind, s);
    }

    pub fn inc(&self, name: &str, labels: &[(&str, &str)], by: f64) {
        self.with_series(name, labels, |_, s| {
            if let Series::Value(v) = s {
                *v += by;
            }
        });
    }

    pub fn observe(&self, name: &str, labels: &[(&str, &str)], value: f64) {
        self.with_series(name, labels, |kind, s| {
            if let (
                Kind::Histogram(bounds),
                Series::Hist {
                    buckets,
                    sum,
                    count,
                },
            ) = (kind, s)
            {
                for (i, b) in bounds.iter().enumerate() {
                    if value <= *b {
                        buckets[i] += 1;
                    }
                }
                *sum += value;
                *count += 1;
            }
        });
    }

    /// Current value of a counter series (tests and diagnostics).
    pub fn value(&self, name: &str, labels: &[(&str, &str)]) -> f64 {
        let key = render_labels(labels);
        self.families
            .lock()
            .ok()
            .and_then(|f| {
                f.get(name).and_then(|fam| match fam.series.get(&key) {
                    Some(Series::Value(v)) => Some(*v),
                    Some(Series::Hist { count, .. }) => Some(*count as f64),
                    None => None,
                })
            })
            .unwrap_or(0.0)
    }

    /// Prometheus text exposition of the process-local families.
    pub fn render(&self, out: &mut String) {
        let Ok(fams) = self.families.lock() else {
            return;
        };
        for (name, fam) in fams.iter() {
            let ty = match fam.kind {
                Kind::Counter => "counter",
                Kind::Histogram(_) => "histogram",
            };
            let _ = writeln!(out, "# HELP {name} {}\n# TYPE {name} {ty}", fam.help);
            for (labels, s) in &fam.series {
                match (fam.kind, s) {
                    (
                        Kind::Histogram(bounds),
                        Series::Hist {
                            buckets,
                            sum,
                            count,
                        },
                    ) => {
                        let sep = if labels.is_empty() { "" } else { "," };
                        for (b, n) in bounds.iter().zip(buckets) {
                            let _ = writeln!(out, "{name}_bucket{{{labels}{sep}le=\"{b}\"}} {n}");
                        }
                        let _ = writeln!(out, "{name}_bucket{{{labels}{sep}le=\"+Inf\"}} {count}");
                        let _ = writeln!(out, "{name}_sum{} {sum}", braces(labels));
                        let _ = writeln!(out, "{name}_count{} {count}", braces(labels));
                    }
                    (_, Series::Value(v)) => {
                        let _ = writeln!(out, "{name}{} {v}", braces(labels));
                    }
                    _ => {}
                }
            }
        }
    }
}

fn braces(labels: &str) -> String {
    if labels.is_empty() {
        String::new()
    } else {
        format!("{{{labels}}}")
    }
}

pub const JOB_KINDS: &[&str] = &["verification", "compile", "drift", "bundle_replay"];
pub const JOB_STATES: &[&str] = &["queued", "running", "succeeded", "failed", "cancelled"];
pub const STATUSES: &[&str] = &[
    "PROVED",
    "COUNTEREXAMPLE",
    "UNKNOWN",
    "NOT_APPLICABLE",
    "INVALID_DOMAIN",
];

// ------------------------------------------------------------------ recording helpers

pub fn job_finished(kind: &str, outcome: &str, seconds: f64) {
    REGISTRY.observe(
        "contractlens_job_duration_seconds",
        &[
            ("kind", one_of(kind, JOB_KINDS)),
            (
                "outcome",
                one_of(
                    outcome,
                    &["succeeded", "failed", "cancelled", "released", "lost"],
                ),
            ),
        ],
        seconds,
    );
}

/// One decided obligation: its status, time and witness (never its content).
pub fn obligation(
    status: &str,
    elapsed_ms: u64,
    reason: Option<&str>,
    witness_validated: Option<bool>,
) {
    REGISTRY.inc(
        "contractlens_obligations_total",
        &[("status", one_of(status, STATUSES))],
        1.0,
    );
    REGISTRY.observe(
        "contractlens_solver_duration_seconds",
        &[],
        elapsed_ms as f64 / 1000.0,
    );
    if status == "UNKNOWN" && reason.is_some_and(|r| r.contains("timeout")) {
        REGISTRY.inc("contractlens_solver_timeouts_total", &[], 1.0);
    }
    if let Some(v) = witness_validated {
        REGISTRY.inc(
            "contractlens_witnesses_total",
            &[("validated", if v { "true" } else { "false" })],
            1.0,
        );
    }
}

pub fn lease_expired() {
    REGISTRY.inc("contractlens_lease_expired_total", &[], 1.0);
}

pub fn job_released() {
    REGISTRY.inc("contractlens_jobs_released_total", &[], 1.0);
}

pub fn stale_results(n: usize) {
    if n > 0 {
        REGISTRY.inc("contractlens_stale_results_total", &[], n as f64);
    }
}

pub fn artifact_bytes(target: &str, bytes: usize) {
    REGISTRY.inc(
        "contractlens_artifact_bytes_total",
        &[("target", one_of(target, &["wasm", "python", "typescript"]))],
        bytes as f64,
    );
}

/// A model-provider call outcome: `ok`, `error`, `denied` (consent or policy), `budget`.
pub fn provider_call(outcome: &str) {
    REGISTRY.inc(
        "contractlens_provider_calls_total",
        &[(
            "outcome",
            one_of(outcome, &["ok", "error", "denied", "budget"]),
        )],
        1.0,
    );
}

/// Objects purged by retention; `class` is a retention class such as `evidence`, `raw`,
/// `audit`, `artifact`, `cas`.
pub fn retention_purged(class: &str, n: u64) {
    REGISTRY.inc(
        "contractlens_retention_purged_total",
        &[(
            "class",
            one_of(
                class,
                &[
                    "evidence", "raw", "audit", "artifact", "cas", "job", "bundle",
                ],
            ),
        )],
        n as f64,
    );
}

pub fn quota_rejected(quota: &str) {
    REGISTRY.inc(
        "contractlens_quota_rejections_total",
        &[(
            "quota",
            one_of(
                quota,
                &["queued_jobs", "storage_bytes", "model_calls", "profile"],
            ),
        )],
        1.0,
    );
}

pub fn webhook_rejected(reason: &str) {
    REGISTRY.inc(
        "contractlens_webhook_rejections_total",
        &[(
            "reason",
            one_of(
                reason,
                &["signature", "stale", "replay", "unbound", "format"],
            ),
        )],
        1.0,
    );
}

// ------------------------------------------------------------------ HTTP middleware

fn method_label(m: &axum::http::Method) -> &'static str {
    one_of(
        m.as_str(),
        &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"],
    )
}

/// Count and time requests by route template (never the concrete path, which holds ids).
pub async fn http_layer(req: Request, next: Next) -> Response {
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "unmatched".into());
    let method = method_label(req.method());
    let start = std::time::Instant::now();
    let resp = next.run(req).await;
    let status = resp.status().as_u16().to_string();
    REGISTRY.inc(
        "contractlens_http_requests_total",
        &[("route", &route), ("method", method), ("status", &status)],
        1.0,
    );
    REGISTRY.observe(
        "contractlens_http_request_duration_seconds",
        &[("route", &route)],
        start.elapsed().as_secs_f64(),
    );
    resp
}

// ------------------------------------------------------------------ exposition

/// Bytes in the local content-addressed store, recomputed at most once a minute (0 when the
/// objects live in an S3 bucket: measure the bucket there).
fn cas_bytes(st: &St) -> u64 {
    let Some(dir) = st.cas.dir() else {
        return 0;
    };
    static CACHE: Mutex<Option<(std::time::Instant, std::path::PathBuf, u64)>> = Mutex::new(None);
    let mut c = match CACHE.lock() {
        Ok(c) => c,
        Err(_) => return 0,
    };
    if let Some((at, p, n)) = c.as_ref()
        && *p == dir
        && at.elapsed() < std::time::Duration::from_secs(60)
    {
        return *n;
    }
    let n = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(|m| m.is_file())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0);
    *c = Some((std::time::Instant::now(), dir.to_path_buf(), n));
    n
}

/// Lines of `*.prom` files in the textfile directory whose metric is allowed here (the
/// backup script writes `contractlens_backup_last_success_timestamp_seconds`).
fn textfile_lines(dir: &str, out: &mut String) {
    const ALLOWED: &[&str] = &[
        "contractlens_backup_last_success_timestamp_seconds",
        "contractlens_backup_duration_seconds",
        "contractlens_backup_bytes",
        "contractlens_restore_drill_last_success_timestamp_seconds",
    ];
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<_> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "prom"))
        .collect();
    files.sort();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else {
            continue;
        };
        for line in text.lines().take(200) {
            let l = line.trim();
            let name = l
                .strip_prefix("# HELP ")
                .or_else(|| l.strip_prefix("# TYPE "))
                .unwrap_or(l)
                .split([' ', '{'])
                .next()
                .unwrap_or("");
            let numeric = l.starts_with('#')
                || l.rsplit(' ')
                    .next()
                    .is_some_and(|v| v.parse::<f64>().is_ok());
            if ALLOWED.contains(&name) && numeric && l.len() <= 300 && !l.contains('"') {
                out.push_str(l);
                out.push('\n');
            }
        }
    }
}

/// The full exposition: store-derived gauges, then process counters and histograms.
pub async fn render(st: &St) -> String {
    let mut out = String::new();
    match st.db.job_counts().await {
        Ok(counts) => {
            let _ = writeln!(
                out,
                "# HELP contractlens_jobs Jobs in the metadata store by kind and state\n# TYPE contractlens_jobs gauge"
            );
            let mut folded: BTreeMap<(&str, &str), u64> = BTreeMap::new();
            for ((k, s), n) in &counts {
                *folded
                    .entry((one_of(k, JOB_KINDS), one_of(s, JOB_STATES)))
                    .or_default() += n;
            }
            let mut queued = 0;
            for ((k, s), n) in &folded {
                if *s == "queued" {
                    queued += n;
                }
                let _ = writeln!(out, "contractlens_jobs{{kind=\"{k}\",state=\"{s}\"}} {n}");
            }
            let _ = writeln!(
                out,
                "# HELP contractlens_queue_depth Jobs waiting to be claimed\n# TYPE contractlens_queue_depth gauge\ncontractlens_queue_depth {queued}"
            );
        }
        Err(e) => {
            tracing::warn!(error = %crate::telemetry::redact(&e), "metrics: job counts unavailable")
        }
    }
    let _ = writeln!(
        out,
        "# HELP contractlens_cas_bytes Bytes in the local content-addressed store\n# TYPE contractlens_cas_bytes gauge\ncontractlens_cas_bytes {}",
        cas_bytes(st)
    );
    let _ = writeln!(
        out,
        "# HELP contractlens_draining Whether this process is draining\n# TYPE contractlens_draining gauge\ncontractlens_draining {}",
        u8::from(st.lifecycle.draining())
    );
    REGISTRY.render(&mut out);
    if let Some(dir) = &st.cfg.telemetry.metrics_textfile_dir {
        textfile_lines(dir, &mut out);
    }
    out
}

fn exposition(text: String) -> Response {
    (
        [("content-type", "text/plain; version=0.0.4; charset=utf-8")],
        text,
    )
        .into_response()
}

/// `GET /metrics` on the API port: instance operators only (metrics are not project data,
/// but they describe the whole instance). The separate `telemetry.metricsBind` listener
/// serves the same text without authentication for an in-cluster scraper.
pub async fn metrics(State(st): State<St>, h: HeaderMap) -> Response {
    match st.auth.authenticate(&h) {
        Ok(p) if p.operator => exposition(render(&st).await),
        Ok(_) => crate::problem::Problem::denied("operator role required").into_response(),
        Err(p) => p.into_response(),
    }
}

/// Serve `/metrics` (no authentication) on a separate listener until the drain ends.
pub async fn serve_metrics(st: St, bind: String) {
    let listener = match tokio::net::TcpListener::bind(&bind).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!(error = %e, bind = %bind, "metrics listener not started");
            return;
        }
    };
    tracing::info!(bind = %bind, "metrics listener started");
    let app = axum::Router::new()
        .route(
            "/metrics",
            axum::routing::get(|State(st): State<St>| async move { exposition(render(&st).await) }),
        )
        .fallback(|| async { StatusCode::NOT_FOUND })
        .with_state(st);
    let _ = axum::serve(listener, app).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_bounded_and_rendered() {
        let r = Registry {
            families: Mutex::new(
                [(
                    "t_total",
                    Family {
                        help: "t",
                        kind: Kind::Counter,
                        series: BTreeMap::new(),
                    },
                )]
                .into_iter()
                .collect(),
            ),
        };
        for i in 0..(MAX_SERIES + 50) {
            r.inc("t_total", &[("route", &format!("/r{i}"))], 1.0);
        }
        assert_eq!(r.value("t_total", &[("route", "other")]), 50.0);
        let mut s = String::new();
        r.render(&mut s);
        assert_eq!(
            s.lines().filter(|l| l.starts_with("t_total{")).count(),
            MAX_SERIES + 1
        );
        assert_eq!(one_of("secret-project", JOB_KINDS), "other");
    }

    #[test]
    fn histograms_are_cumulative() {
        REGISTRY.observe(
            "contractlens_job_duration_seconds",
            &[("kind", "drift"), ("outcome", "lost")],
            0.7,
        );
        let mut s = String::new();
        REGISTRY.render(&mut s);
        assert!(s.contains(
            "contractlens_job_duration_seconds_bucket{kind=\"drift\",outcome=\"lost\",le=\"0.5\"} 0"
        ));
        assert!(s.contains(
            "contractlens_job_duration_seconds_bucket{kind=\"drift\",outcome=\"lost\",le=\"1\"} 1"
        ));
        assert!(s.contains(
            "contractlens_job_duration_seconds_count{kind=\"drift\",outcome=\"lost\"} 1"
        ));
    }

    #[test]
    fn textfile_passes_only_allowed_numeric_lines() {
        let d = std::env::temp_dir().join(format!("cl-prom-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join("backup.prom"),
            "# TYPE contractlens_backup_last_success_timestamp_seconds gauge\ncontractlens_backup_last_success_timestamp_seconds 1767225600\nother_metric 1\ncontractlens_backup_bytes{path=\"/secret\"} 3\ncontractlens_backup_bytes abc\n",
        )
        .unwrap();
        let mut out = String::new();
        textfile_lines(&d.to_string_lossy(), &mut out);
        assert_eq!(
            out,
            "# TYPE contractlens_backup_last_success_timestamp_seconds gauge\ncontractlens_backup_last_success_timestamp_seconds 1767225600\n"
        );
    }
}
