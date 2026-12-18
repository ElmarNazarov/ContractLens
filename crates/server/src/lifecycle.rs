//! Process lifecycle (CL-FR-38, CL-NFR-16, §17.4 "graceful drain on update"): shutdown
//! signals, the drain state reported by `/ready`, the heartbeat file read by container
//! probes, the transport policy a team listener must satisfy, and the optional TLS listener.
//!
//! Drain order on SIGTERM or SIGINT: `/ready` answers 503 at once, the API stops accepting
//! connections and ends server-sent event streams with an `end` event, workers stop claiming
//! jobs, running jobs get the drain timeout to finish, and a job still running then is handed
//! back to the queue (lease-fenced, without consuming a retry) for another worker.
use crate::state::{Config, St};
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use tokio::sync::watch;

/// Drain state shared by the API (readiness, event streams) and the process (shutdown).
pub struct Lifecycle {
    draining: watch::Sender<bool>,
}

impl Default for Lifecycle {
    fn default() -> Self {
        Lifecycle {
            draining: watch::channel(false).0,
        }
    }
}

impl Lifecycle {
    /// True once shutdown began: `/ready` fails and event streams end.
    pub fn draining(&self) -> bool {
        *self.draining.borrow()
    }

    pub fn begin_drain(&self) {
        self.draining.send_replace(true);
    }

    /// Resolves when the drain begins (at once if it already began).
    pub async fn drained(&self) {
        let mut rx = self.draining.subscribe();
        let _ = rx.wait_for(|d| *d).await;
    }
}

/// Waits for SIGTERM or SIGINT (Ctrl-C on platforms without Unix signals) and names it.
pub async fn shutdown_signal() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => tokio::select! {
                _ = term.recv() => "SIGTERM",
                _ = tokio::signal::ctrl_c() => "SIGINT",
            },
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
                "SIGINT"
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "Ctrl-C"
    }
}

/// Resolves on every SIGHUP (never on platforms without Unix signals).
pub async fn reload_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        static HUP: std::sync::OnceLock<tokio::sync::Mutex<Option<tokio::signal::unix::Signal>>> =
            std::sync::OnceLock::new();
        let cell = HUP.get_or_init(|| tokio::sync::Mutex::new(signal(SignalKind::hangup()).ok()));
        let mut guard = cell.lock().await;
        match guard.as_mut() {
            Some(s) => {
                s.recv().await;
            }
            None => std::future::pending::<()>().await,
        }
    }
    #[cfg(not(unix))]
    std::future::pending::<()>().await
}

/// `GET /ready`: 200 when this process accepts work, 503 while draining or when the metadata
/// store does not answer. `/health` stays a pure liveness check.
pub async fn ready(State(st): State<St>) -> Response {
    if st.lifecycle.draining() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"status": "draining"})),
        )
            .into_response();
    }
    match st.db.ping().await {
        Ok(()) => Json(json!({"status": "ready"})).into_response(),
        Err(e) => {
            tracing::warn!(error = %crate::telemetry::redact(&e), "readiness: metadata store unavailable");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(json!({"status": "unavailable"})),
            )
                .into_response()
        }
    }
}

/// Heartbeat document written to `heartbeatFile` every few seconds.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    /// Unix time in milliseconds of the last write.
    pub at: u64,
    pub role: String,
    pub draining: bool,
    /// Whether the metadata store answered the last ping.
    pub ready: bool,
}

/// Write the heartbeat file until the process exits: liveness probes read its age (the
/// runtime is responsive), readiness probes its `ready` flag. Workers keep `ingress: []`.
pub fn spawn_heartbeat(st: St, path: String, role: String) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            let db_ok = st.db.ping().await.is_ok();
            let draining = st.lifecycle.draining();
            let hb = Heartbeat {
                at: crate::db::now_ms(),
                role: role.clone(),
                draining,
                ready: db_ok && !draining,
            };
            let tmp = format!("{path}.tmp");
            let text = serde_json::to_vec(&hb).unwrap_or_default();
            if let Err(e) = std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path)) {
                tracing::warn!(error = %e, "heartbeat file not written");
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                _ = st.lifecycle.drained(), if !draining => {}
            }
        }
    })
}

/// `contractlens-server probe [--ready] [--max-age SECONDS] [FILE]`: exit 0 when the
/// heartbeat file is fresh (and, with `--ready`, reports ready), 1 otherwise.
pub fn probe(args: &[String]) -> i32 {
    let mut ready = false;
    let mut max_age = 30u64;
    let mut file = std::env::var("CONTRACTLENS_HEARTBEAT_FILE").ok();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--ready" => ready = true,
            "--http" => {
                i += 1;
                return match args.get(i) {
                    Some(target) => probe_http(target),
                    None => {
                        eprintln!("probe: --http needs HOST:PORT/PATH");
                        2
                    }
                };
            }
            "--max-age" => {
                i += 1;
                match args.get(i).and_then(|v| v.parse().ok()) {
                    Some(v) => max_age = v,
                    None => {
                        eprintln!("probe: --max-age needs a number of seconds");
                        return 2;
                    }
                }
            }
            f => file = Some(f.to_string()),
        }
        i += 1;
    }
    let Some(file) = file else {
        eprintln!("probe: no heartbeat file (argument or CONTRACTLENS_HEARTBEAT_FILE)");
        return 2;
    };
    let hb: Heartbeat = match std::fs::read(&file)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(h) => h,
        Err(e) => {
            eprintln!("probe: {file}: {e}");
            return 1;
        }
    };
    let age = crate::db::now_ms().saturating_sub(hb.at) / 1000;
    if age > max_age {
        eprintln!("probe: heartbeat is {age} s old (limit {max_age} s)");
        return 1;
    }
    if ready && !hb.ready {
        eprintln!(
            "probe: not ready ({})",
            if hb.draining {
                "draining"
            } else {
                "metadata store unavailable"
            }
        );
        return 1;
    }
    0
}

/// `probe --http HOST:PORT/PATH`: plain HTTP GET on the local listener (container health checks
/// without curl in the image); exit 0 on a 2xx status.
fn probe_http(target: &str) -> i32 {
    use std::io::{Read, Write};
    let (addr, path) = match target.find('/') {
        Some(i) => (&target[..i], &target[i..]),
        None => (target, "/health"),
    };
    let timeout = std::time::Duration::from_secs(3);
    let result = (|| -> std::io::Result<String> {
        let sock = std::net::ToSocketAddrs::to_socket_addrs(addr)?
            .next()
            .ok_or_else(|| std::io::Error::other("no address"))?;
        let mut s = std::net::TcpStream::connect_timeout(&sock, timeout)?;
        s.set_read_timeout(Some(timeout))?;
        s.set_write_timeout(Some(timeout))?;
        write!(
            s,
            "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
        )?;
        let mut head = [0u8; 64];
        let n = s.read(&mut head)?;
        Ok(String::from_utf8_lossy(&head[..n]).to_string())
    })();
    match result {
        Ok(head) if head.split(' ').nth(1).is_some_and(|c| c.starts_with('2')) => 0,
        Ok(head) => {
            eprintln!("probe: {target}: {}", head.lines().next().unwrap_or(""));
            1
        }
        Err(e) => {
            eprintln!("probe: {target}: {e}");
            1
        }
    }
}

/// Transport security of the API listener (§17.3 "team OIDC plus TLS").
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TlsConfig {
    /// PEM certificate chain; with `keyFile` the API serves HTTPS itself.
    #[serde(default)]
    pub cert_file: Option<String>,
    /// PEM private key (PKCS#8, PKCS#1 or SEC1).
    #[serde(default)]
    pub key_file: Option<String>,
    /// `proxy`: an ingress or reverse proxy in front of this listener terminates TLS, so a
    /// team server may listen on a non-loopback address in plain HTTP. An explicit
    /// declaration, never a default.
    #[serde(default)]
    pub terminated_by: Option<String>,
}

impl TlsConfig {
    pub fn serves_tls(&self) -> bool {
        self.cert_file.is_some() && self.key_file.is_some()
    }
}

/// A team server listening beyond loopback must serve TLS itself or declare that a proxy
/// terminates it. Worker-only processes open no listener and are not checked.
pub fn check_transport(cfg: &Config) -> Result<(), String> {
    let t = &cfg.tls;
    if t.cert_file.is_some() != t.key_file.is_some() {
        return Err("tls.certFile and tls.keyFile must be set together".into());
    }
    if let Some(by) = &t.terminated_by
        && by != "proxy"
    {
        return Err(format!("tls.terminatedBy must be \"proxy\" (got \"{by}\")"));
    }
    if cfg.mode != "team" || cfg.role == "worker" {
        return Ok(());
    }
    let addr: std::net::SocketAddr = cfg.bind.parse().map_err(|e| format!("bind: {e}"))?;
    if addr.ip().is_loopback() || t.serves_tls() || t.terminated_by.is_some() {
        return Ok(());
    }
    Err(format!(
        "team mode refuses to serve plain HTTP on the non-loopback address {}: set tls.certFile and tls.keyFile, or declare tls.terminatedBy: proxy when an ingress or proxy terminates TLS",
        cfg.bind
    ))
}

/// Build a rustls acceptor from the configured PEM files.
pub fn tls_acceptor(t: &TlsConfig) -> Result<tokio_rustls::TlsAcceptor, String> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let (Some(cert), Some(key)) = (&t.cert_file, &t.key_file) else {
        return Err("tls.certFile and tls.keyFile are required".into());
    };
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_file_iter(cert)
        .map_err(|e| format!("{cert}: {e}"))?
        .collect::<Result<_, _>>()
        .map_err(|e| format!("{cert}: {e}"))?;
    if certs.is_empty() {
        return Err(format!("{cert}: no certificate"));
    }
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| format!("{key}: {e}"))?;
    // ring keeps the build free of a C/CMake toolchain (aws-lc-rs); it offers no
    // post-quantum key exchange, which rustls marks with a deprecation.
    #[allow(deprecated)]
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| format!("tls: {e}"))?;
    let mut config = config;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config)))
}

/// Serve `app` over TLS until `shutdown` resolves, then wait up to `grace` for open
/// connections (event streams end on their own once the drain began).
pub async fn serve_tls(
    listener: tokio::net::TcpListener,
    app: axum::Router,
    acceptor: tokio_rustls::TlsAcceptor,
    shutdown: impl std::future::Future<Output = ()>,
    grace: Duration,
) {
    use hyper_util::rt::{TokioExecutor, TokioIo};
    use tower::ServiceExt as _;
    let graceful = hyper_util::server::graceful::GracefulShutdown::new();
    let builder = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new());
    tokio::pin!(shutdown);
    loop {
        let (tcp, _) = tokio::select! {
            r = listener.accept() => match r {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(error = %e, "accept failed");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            _ = &mut shutdown => break,
        };
        let acceptor = acceptor.clone();
        let app = app.clone();
        let builder = builder.clone();
        let watcher = graceful.watcher();
        tokio::spawn(async move {
            let tls =
                match tokio::time::timeout(Duration::from_secs(10), acceptor.accept(tcp)).await {
                    Ok(Ok(s)) => s,
                    _ => return,
                };
            let svc =
                hyper::service::service_fn(move |req: hyper::Request<hyper::body::Incoming>| {
                    app.clone().oneshot(req.map(axum::body::Body::new))
                });
            let conn = builder.serve_connection_with_upgrades(TokioIo::new(tls), svc);
            let _ = watcher.watch(conn.into_owned()).await;
        });
    }
    drop(listener);
    tokio::select! {
        _ = graceful.shutdown() => {}
        _ = tokio::time::sleep(grace) => tracing::warn!("connections still open after the drain grace period"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(v: serde_json::Value) -> Config {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn team_mode_beyond_loopback_needs_tls_or_a_declared_proxy() {
        let plain = cfg(json!({"mode": "team", "bind": "0.0.0.0:8080"}));
        assert!(check_transport(&plain).unwrap_err().contains("plain HTTP"));
        let proxy =
            cfg(json!({"mode": "team", "bind": "0.0.0.0:8080", "tls": {"terminatedBy": "proxy"}}));
        assert!(check_transport(&proxy).is_ok());
        let tls = cfg(
            json!({"mode": "team", "bind": "0.0.0.0:8080", "tls": {"certFile": "c.pem", "keyFile": "k.pem"}}),
        );
        assert!(check_transport(&tls).is_ok());
        let half =
            cfg(json!({"mode": "team", "bind": "0.0.0.0:8080", "tls": {"certFile": "c.pem"}}));
        assert!(check_transport(&half).is_err());
        let other =
            cfg(json!({"mode": "team", "bind": "0.0.0.0:8080", "tls": {"terminatedBy": "yes"}}));
        assert!(check_transport(&other).is_err());
        assert!(check_transport(&cfg(json!({"mode": "team", "bind": "127.0.0.1:8080"}))).is_ok());
        assert!(check_transport(&cfg(json!({"mode": "team", "bind": "[::1]:8080"}))).is_ok());
        // A worker opens no listener.
        assert!(
            check_transport(&cfg(
                json!({"mode": "team", "bind": "0.0.0.0:8080", "role": "worker"})
            ))
            .is_ok()
        );
    }

    #[test]
    fn probe_checks_age_and_readiness() {
        let d = std::env::temp_dir().join(format!("cl-probe-{}", uuid::Uuid::new_v4().simple()));
        let f = d.to_string_lossy().to_string();
        let write = |at: u64, ready: bool| {
            std::fs::write(
                &d,
                serde_json::to_vec(&Heartbeat {
                    at,
                    role: "worker".into(),
                    draining: !ready,
                    ready,
                })
                .unwrap(),
            )
            .unwrap()
        };
        write(crate::db::now_ms(), true);
        assert_eq!(probe(std::slice::from_ref(&f)), 0);
        assert_eq!(probe(&["--ready".into(), f.clone()]), 0);
        write(crate::db::now_ms(), false);
        assert_eq!(probe(std::slice::from_ref(&f)), 0);
        assert_eq!(probe(&["--ready".into(), f.clone()]), 1);
        write(crate::db::now_ms() - 120_000, true);
        assert_eq!(probe(std::slice::from_ref(&f)), 1);
        assert_eq!(probe(&["--max-age".into(), "300".into(), f.clone()]), 0);
        std::fs::remove_file(&d).unwrap();
        assert_eq!(probe(&[f]), 1);
    }
}
