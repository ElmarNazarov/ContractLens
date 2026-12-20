//! `contractlens-server`: REST API (/v1) and job worker.
//!
//! ```text
//! contractlens-server [--config server.yaml] [--bind ADDR] [--data DIR] [--role api|worker|all]
//! contractlens-server migrate [--check] [--config server.yaml]
//! contractlens-server hash-token <TOKEN>
//! contractlens-server probe [--ready] [--max-age SECONDS] [HEARTBEAT_FILE]
//! contractlens-server probe --http HOST:PORT/PATH
//! ```
//!
//! Configuration: the `--config` file (or `CONTRACTLENS_SERVER_CONFIG`), then environment
//! variables, then flags. Every key and variable is listed in docs/operations/configuration.md.
use contractlens_server::{api, lifecycle, metrics, state, telemetry, worker};
use serde_json::Value;
use std::sync::Arc;
use std::time::Duration;

fn usage() -> ! {
    eprintln!(
        "usage: contractlens-server [--config FILE] [--bind ADDR] [--data DIR] [--role api|worker|all]\n       contractlens-server hash-token TOKEN\n       contractlens-server probe [--ready] [--max-age SECONDS] [FILE]\n       contractlens-server probe --http HOST:PORT/PATH\n       contractlens-server migrate [--check] [--config FILE]"
    );
    std::process::exit(2)
}

/// Environment variables mapped to configuration keys (dotted keys are nested).
const ENV_STRINGS: &[(&str, &str)] = &[
    ("CONTRACTLENS_MODE", "mode"),
    ("CONTRACTLENS_BIND", "bind"),
    ("CONTRACTLENS_ROLE", "role"),
    ("CONTRACTLENS_DATA_DIR", "dataDir"),
    (
        "CONTRACTLENS_DATABASE_PASSWORD_FILE",
        "databasePasswordFile",
    ),
    ("CONTRACTLENS_AI_WORKER_URL", "aiWorkerUrl"),
    ("CONTRACTLENS_AI_TOKEN_FILE", "aiWorkerTokenFile"),
    ("CONTRACTLENS_SIGNING_KEY_FILE", "signingKeyFile"),
    ("CONTRACTLENS_WEBHOOK_SECRET_FILE", "webhookSecretFile"),
    ("CONTRACTLENS_WEBHOOK_SECRETS_DIR", "webhookSecretsDir"),
    ("CONTRACTLENS_HEARTBEAT_FILE", "heartbeatFile"),
    ("CONTRACTLENS_TOKENS_FILE", "auth.tokensFile"),
    // Content-addressed store location. S3 credentials come only from the file named here,
    // never from the environment itself.
    ("CONTRACTLENS_CAS_KIND", "cas.kind"),
    ("CONTRACTLENS_CAS_DIR", "cas.dir"),
    ("CONTRACTLENS_CAS_BUCKET", "cas.bucket"),
    ("CONTRACTLENS_CAS_ENDPOINT", "cas.endpoint"),
    ("CONTRACTLENS_CAS_REGION", "cas.region"),
    ("CONTRACTLENS_CAS_PREFIX", "cas.prefix"),
    ("CONTRACTLENS_CAS_CREDENTIALS_FILE", "cas.credentialsFile"),
    ("CONTRACTLENS_TLS_CERT_FILE", "tls.certFile"),
    ("CONTRACTLENS_TLS_KEY_FILE", "tls.keyFile"),
    ("CONTRACTLENS_TLS_TERMINATED_BY", "tls.terminatedBy"),
    ("CONTRACTLENS_LOG_FORMAT", "telemetry.logFormat"),
    ("CONTRACTLENS_LOG", "telemetry.logLevel"),
    ("CONTRACTLENS_OTLP_ENDPOINT", "telemetry.otlpEndpoint"),
    ("CONTRACTLENS_METRICS_BIND", "telemetry.metricsBind"),
    (
        "CONTRACTLENS_METRICS_TEXTFILE_DIR",
        "telemetry.metricsTextfileDir",
    ),
];

/// Numeric environment variables mapped to configuration keys.
const ENV_NUMBERS: &[(&str, &str)] = &[
    ("CONTRACTLENS_WORKERS", "workers"),
    ("CONTRACTLENS_LEASE_MS", "leaseMs"),
    ("CONTRACTLENS_DRAIN_TIMEOUT_MS", "drainTimeoutMs"),
    ("CONTRACTLENS_MAX_BODY_BYTES", "maxBodyBytes"),
    (
        "CONTRACTLENS_MAX_QUEUED_JOBS_PER_PROJECT",
        "maxQueuedJobsPerProject",
    ),
    (
        "CONTRACTLENS_MAX_RUNNING_JOBS_PER_PROJECT",
        "quotas.maxRunningJobsPerProject",
    ),
    (
        "CONTRACTLENS_MAX_STORAGE_BYTES_PER_PROJECT",
        "quotas.maxStorageBytesPerProject",
    ),
    (
        "CONTRACTLENS_MAX_MODEL_CALLS_PER_DAY",
        "quotas.maxModelCallsPerDay",
    ),
    (
        "CONTRACTLENS_MAX_SOLVER_MEMORY_MB",
        "quotas.maxSolverMemoryMb",
    ),
];

fn env(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn set_path(cfg: &mut Value, key: &str, v: Value) {
    let mut cur = cfg;
    let parts: Vec<&str> = key.split('.').collect();
    for p in &parts[..parts.len() - 1] {
        if !cur[*p].is_object() {
            cur[*p] = serde_json::json!({});
        }
        cur = &mut cur[*p];
    }
    cur[parts[parts.len() - 1]] = v;
}

fn read_secret_file(var: &str, path: &str) -> String {
    match std::fs::read_to_string(path) {
        Ok(t) => t.trim().to_string(),
        Err(e) => {
            eprintln!("{var}: {path}: {e}");
            std::process::exit(2)
        }
    }
}

/// Assemble the configuration document from the file, the environment and the flags.
fn load_config(args: &[String]) -> state::Config {
    let mut cfg_path = env("CONTRACTLENS_SERVER_CONFIG");
    let mut over: Vec<(String, String)> = vec![];
    let mut i = 0;
    while i < args.len() {
        let v = args.get(i + 1).cloned().unwrap_or_else(|| usage());
        match args[i].as_str() {
            "--config" => cfg_path = Some(v),
            "--bind" => over.push(("bind".into(), v)),
            "--data" => over.push(("dataDir".into(), v)),
            "--role" => over.push(("role".into(), v)),
            _ => usage(),
        }
        i += 2;
    }
    let mut cfg: Value = match &cfg_path {
        Some(p) => {
            let text = std::fs::read_to_string(p).unwrap_or_else(|e| {
                eprintln!("{p}: {e}");
                std::process::exit(2)
            });
            let parsed = contractlens_core::srcmap::parse(
                &text,
                &contractlens_core::limits::Limits::for_mappings(),
            )
            .unwrap_or_else(|d| {
                eprintln!("{p}: {}", d.message);
                std::process::exit(2)
            });
            parsed.value
        }
        None => serde_json::json!({}),
    };
    // The database URL: a secret file wins over the plain variable (keep credentials out of
    // environment dumps).
    if let Some(f) = env("CONTRACTLENS_DATABASE_URL_FILE") {
        cfg["databaseUrl"] = read_secret_file("CONTRACTLENS_DATABASE_URL_FILE", &f).into();
    } else if let Some(u) = env("CONTRACTLENS_DATABASE_URL") {
        cfg["databaseUrl"] = u.into();
    }
    for (var, key) in ENV_STRINGS {
        if let Some(v) = env(var) {
            set_path(&mut cfg, key, v.into());
        }
    }
    if env("CONTRACTLENS_CAS_ALLOW_HTTP").as_deref() == Some("true") {
        set_path(&mut cfg, "cas.allowHttp", true.into());
    }
    for (var, key) in ENV_NUMBERS {
        if let Some(v) = env(var) {
            match v.parse::<u64>() {
                Ok(n) => set_path(&mut cfg, key, n.into()),
                Err(_) => {
                    eprintln!("{var}: expected a non-negative integer");
                    std::process::exit(2)
                }
            }
        }
    }
    // `CONTRACTLENS_TOKENS=principal:sha256hex[:operator][:exp=UNIXSECONDS],...` adds hashed
    // static tokens (prefer CONTRACTLENS_TOKENS_FILE, which is re-read on change).
    if let Some(list) = env("CONTRACTLENS_TOKENS") {
        let entries = contractlens_server::auth::parse_token_list(&list).unwrap_or_else(|e| {
            eprintln!("CONTRACTLENS_TOKENS: {e}");
            std::process::exit(2)
        });
        if !cfg["auth"].is_object() {
            cfg["auth"] = serde_json::json!({});
        }
        if !cfg["auth"]["tokens"].is_array() {
            cfg["auth"]["tokens"] = serde_json::json!([]);
        }
        for e in entries {
            cfg["auth"]["tokens"]
                .as_array_mut()
                .expect("array")
                .push(serde_json::to_value(e).expect("token entry"));
        }
    }
    // Command-line flags win over the environment and the configuration file.
    for (k, v) in over {
        cfg[k] = v.into();
    }
    serde_json::from_value(cfg).unwrap_or_else(|e| {
        eprintln!("invalid server configuration: {e}");
        std::process::exit(2)
    })
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("hash-token") => {
            let Some(t) = args.get(1) else { usage() };
            println!("{}", contractlens_server::auth::token_hash(t));
            return;
        }
        Some("probe") => std::process::exit(lifecycle::probe(&args[1..])),
        Some("migrate") => {
            // Apply (or with --check only report) PostgreSQL schema migrations and exit.
            let mut rest = args[1..].to_vec();
            let check = rest
                .iter()
                .position(|a| a == "--check")
                .map(|i| rest.remove(i));
            let cfg = load_config(&rest);
            telemetry::init(&cfg.telemetry, &cfg.mode);
            std::process::exit(contractlens_server::migrate::cli(&cfg, check.is_some()).await)
        }
        _ => {}
    }
    let cfg = load_config(&args);
    telemetry::init(&cfg.telemetry, &cfg.mode);
    let role = cfg.role.clone();
    let bind = cfg.bind.clone();
    let max_body = cfg.max_body_bytes;
    let grace = Duration::from_millis(cfg.drain_timeout_ms);
    let st = Arc::new(state::AppState::new(cfg).await.unwrap_or_else(|e| {
        tracing::error!(error = %telemetry::redact(&e), "startup failed");
        std::process::exit(5)
    }));
    if st.cfg.mode == "team" && st.signing_key.is_none() && role != "worker" {
        tracing::warn!(
            "no signing key (signingKeyFile): bundles exported by this server are unsigned (\"signed\": false)"
        );
    }

    // Shutdown: the first SIGTERM/SIGINT starts the drain, a second one exits at once.
    {
        let st = st.clone();
        tokio::spawn(async move {
            let sig = lifecycle::shutdown_signal().await;
            tracing::info!(signal = sig, "shutdown requested: draining");
            st.lifecycle.begin_drain();
            let sig = lifecycle::shutdown_signal().await;
            tracing::warn!(
                signal = sig,
                "second signal: exiting without waiting for the drain"
            );
            std::process::exit(130);
        });
    }
    // Rotated credentials: reload on SIGHUP and when the files change.
    {
        let st = st.clone();
        tokio::spawn(async move {
            loop {
                let hup = tokio::select! {
                    _ = lifecycle::reload_signal() => true,
                    _ = tokio::time::sleep(Duration::from_secs(30)) => false,
                };
                let r = if hup {
                    st.auth.reload().map(|_| true)
                } else {
                    st.auth.reload_if_changed()
                };
                match r {
                    Ok(true) => tracing::info!("credentials reloaded"),
                    Ok(false) => {}
                    Err(e) => {
                        tracing::error!(error = %telemetry::redact(&e), "credential reload failed; previous credentials stay in force")
                    }
                }
            }
        });
    }
    if let Some(path) = st.cfg.heartbeat_file.clone() {
        lifecycle::spawn_heartbeat(st.clone(), path, role.clone());
    }
    if let Some(mb) = st.cfg.telemetry.metrics_bind.clone() {
        tokio::spawn(metrics::serve_metrics(st.clone(), mb));
    }

    let workers = (role == "worker" || role == "all").then(|| {
        // Scheduled retention expiry and reaper (one run at a time across processes).
        let maintenance = contractlens_server::retention::spawn(st.clone());
        (worker::spawn(st.clone()), maintenance)
    });
    let drain_workers = {
        let st = st.clone();
        async move {
            if let Some((w, maintenance)) = workers {
                st.lifecycle.drained().await;
                // A maintenance run in progress gets the same grace period as running jobs;
                // cut short, it is repeated by the next scheduled run.
                let finish = async {
                    if let Some(m) = maintenance {
                        let _ = tokio::time::timeout(grace, m).await;
                    }
                };
                tokio::join!(w.drain(grace), finish);
                tracing::info!("workers drained");
            }
        }
    };
    if role == "worker" {
        tracing::info!(worker = %st.worker_id, backend = st.db.backend(), "contractlens worker running");
        drain_workers.await;
        return;
    }

    let app = api::router(st.clone())
        .layer(axum::middleware::from_fn(metrics::http_layer))
        .layer(axum::middleware::from_fn(telemetry::http_layer))
        .layer(axum::extract::DefaultBodyLimit::max(max_body))
        .layer(axum::middleware::from_fn(contractlens_server::middleware));
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .unwrap_or_else(|e| {
            tracing::error!(bind = %bind, error = %e, "bind failed");
            std::process::exit(5)
        });
    let tls = st.cfg.tls.serves_tls();
    tracing::info!(
        bind = %bind,
        scheme = if tls { "https" } else { "http" },
        mode = %st.cfg.mode,
        backend = st.db.backend(),
        "contractlens-server listening"
    );
    let serve = {
        let st = st.clone();
        async move {
            if tls {
                let acceptor = lifecycle::tls_acceptor(&st.cfg.tls).unwrap_or_else(|e| {
                    tracing::error!(error = %e, "TLS configuration");
                    std::process::exit(5)
                });
                let shutdown = {
                    let st = st.clone();
                    async move { st.lifecycle.drained().await }
                };
                lifecycle::serve_tls(listener, app, acceptor, shutdown, grace).await;
            } else {
                let shutdown = {
                    let st = st.clone();
                    async move { st.lifecycle.drained().await }
                };
                let server = axum::serve(listener, app).with_graceful_shutdown(shutdown);
                // Requests still open after the drain grace period do not hold the exit.
                tokio::select! {
                    r = server => if let Err(e) = r { tracing::error!(error = %e, "server error") },
                    _ = async { st.lifecycle.drained().await; tokio::time::sleep(grace).await } => {
                        tracing::warn!("connections still open after the drain grace period");
                    }
                }
            }
        }
    };
    tokio::join!(serve, drain_workers);
    tracing::info!("shutdown complete");
}
