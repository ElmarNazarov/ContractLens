//! `contractlens-server`: REST API (/v1) and job worker.
//!
//! ```text
//! contractlens-server [--config server.yaml] [--bind ADDR] [--data DIR] [--role api|worker|all]
//! contractlens-server migrate [--check] [--config server.yaml]
//! contractlens-server hash-token <TOKEN>
//! ```
use contractlens_server::{api, problem, state, worker};
use std::sync::Arc;

fn usage() -> ! {
    eprintln!(
        "usage: contractlens-server [--config FILE] [--bind ADDR] [--data DIR] [--role api|worker|all] | migrate [--check] [--config FILE] | hash-token TOKEN"
    );
    std::process::exit(2)
}

#[tokio::main]
async fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("hash-token") {
        let Some(t) = args.get(1) else { usage() };
        println!("{}", contractlens_server::auth::token_hash(t));
        return;
    }
    // `migrate [--check]`: apply (or only report) PostgreSQL schema migrations and exit.
    let migrate = args.first().map(String::as_str) == Some("migrate");
    let mut check = false;
    if migrate {
        args.remove(0);
        if let Some(i) = args.iter().position(|a| a == "--check") {
            args.remove(i);
            check = true;
        }
    }
    let mut cfg_path = std::env::var("CONTRACTLENS_SERVER_CONFIG").ok();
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
    let mut cfg: serde_json::Value = match &cfg_path {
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
    if let Some(u) = std::env::var("CONTRACTLENS_DATABASE_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    {
        cfg["databaseUrl"] = u.into();
    }
    for (env, key) in [
        ("CONTRACTLENS_MODE", "mode"),
        ("CONTRACTLENS_BIND", "bind"),
        ("CONTRACTLENS_ROLE", "role"),
        ("CONTRACTLENS_DATA_DIR", "dataDir"),
        ("CONTRACTLENS_AI_WORKER_URL", "aiWorkerUrl"),
        ("CONTRACTLENS_AI_TOKEN_FILE", "aiWorkerTokenFile"),
        ("CONTRACTLENS_SIGNING_KEY_FILE", "signingKeyFile"),
        ("CONTRACTLENS_WEBHOOK_SECRET_FILE", "webhookSecretFile"),
        ("CONTRACTLENS_WEBHOOK_SECRETS_DIR", "webhookSecretsDir"),
    ] {
        if let Some(v) = std::env::var(env)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        {
            cfg[key] = v.into();
        }
    }
    // Content-addressed store location. S3 credentials come only from the file named by
    // CONTRACTLENS_CAS_CREDENTIALS_FILE, never from the environment itself.
    for (env, key) in [
        ("CONTRACTLENS_CAS_KIND", "kind"),
        ("CONTRACTLENS_CAS_DIR", "dir"),
        ("CONTRACTLENS_CAS_BUCKET", "bucket"),
        ("CONTRACTLENS_CAS_ENDPOINT", "endpoint"),
        ("CONTRACTLENS_CAS_REGION", "region"),
        ("CONTRACTLENS_CAS_PREFIX", "prefix"),
        ("CONTRACTLENS_CAS_CREDENTIALS_FILE", "credentialsFile"),
    ] {
        if let Some(v) = std::env::var(env)
            .ok()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        {
            if !cfg["cas"].is_object() {
                cfg["cas"] = serde_json::json!({});
            }
            cfg["cas"][key] = v.into();
        }
    }
    if std::env::var("CONTRACTLENS_CAS_ALLOW_HTTP").is_ok_and(|v| v.trim() == "true") {
        if !cfg["cas"].is_object() {
            cfg["cas"] = serde_json::json!({});
        }
        cfg["cas"]["allowHttp"] = true.into();
    }
    // `CONTRACTLENS_TOKENS=principal:sha256hex[:operator],...` adds hashed static tokens.
    if let Ok(list) = std::env::var("CONTRACTLENS_TOKENS") {
        for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let parts: Vec<&str> = item.split(':').collect();
            if parts.len() < 2 || parts[1].len() != 64 {
                eprintln!("CONTRACTLENS_TOKENS: expected principal:sha256hex[:operator]");
                std::process::exit(2)
            }
            if cfg["auth"].is_null() {
                cfg["auth"] = serde_json::json!({});
            }
            if cfg["auth"]["tokens"].is_null() {
                cfg["auth"]["tokens"] = serde_json::json!([]);
            }
            cfg["auth"]["tokens"].as_array_mut().expect("array").push(serde_json::json!({"principal": parts[0], "sha256": parts[1], "operator": parts.get(2) == Some(&"operator")}));
        }
    }
    if let Ok(w) = std::env::var("CONTRACTLENS_WORKERS") {
        cfg["workers"] = w.parse::<u64>().unwrap_or(2).into();
    }
    // Command-line flags win over the environment and the configuration file.
    for (k, v) in over {
        cfg[k] = v.into();
    }
    let cfg: state::Config = serde_json::from_value(cfg).unwrap_or_else(|e| {
        eprintln!("invalid server configuration: {e}");
        std::process::exit(2)
    });
    if migrate {
        std::process::exit(contractlens_server::migrate::cli(&cfg, check).await);
    }
    let role = cfg.role.clone();
    let bind = cfg.bind.clone();
    let max_body = cfg.max_body_bytes;
    let st = Arc::new(state::AppState::new(cfg).await.unwrap_or_else(|e| {
        eprintln!("startup failed: {e}");
        std::process::exit(5)
    }));
    if role == "worker" || role == "all" {
        worker::spawn(st.clone());
        // Scheduled retention expiry and reaper (one run at a time across processes).
        contractlens_server::retention::spawn(st.clone());
    }
    if role == "worker" {
        eprintln!("contractlens worker {} running", st.worker_id);
        tokio::signal::ctrl_c().await.ok();
        return;
    }
    let app = api::router(st.clone())
        .layer(axum::extract::DefaultBodyLimit::max(max_body))
        .layer(axum::middleware::from_fn(contractlens_server::middleware));
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .unwrap_or_else(|e| {
            eprintln!("bind {bind}: {e}");
            std::process::exit(5)
        });
    eprintln!(
        "contractlens-server listening on http://{bind} (mode {}, metadata {})",
        st.cfg.mode,
        st.db.backend()
    );
    let _ = problem::request_id;
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            tokio::signal::ctrl_c().await.ok();
        })
        .await
        .unwrap_or_else(|e| eprintln!("server error: {e}"));
}
