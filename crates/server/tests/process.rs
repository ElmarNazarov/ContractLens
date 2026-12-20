//! The server binary as operators run it: TLS listener, transport policy, structured logs
//! with request ids, SIGTERM drain, heartbeat probes and file-based secrets (CL-FR-38,
//! CL-NFR-16).
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_contractlens-server");

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cl-proc-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A running server whose stderr is collected line by line.
struct Server {
    child: Child,
    log: Arc<Mutex<Vec<String>>>,
    port: u16,
}

fn start(dir: &std::path::Path, cfg: Value, env: &[(&str, &str)]) -> Server {
    let port = free_port();
    let mut cfg = cfg;
    cfg["dataDir"] = json!(dir.join("data").to_string_lossy());
    if cfg.get("bind").is_none() {
        cfg["bind"] = json!(format!("127.0.0.1:{port}"));
    }
    let file = dir.join("server.json");
    std::fs::write(&file, cfg.to_string()).unwrap();
    let mut cmd = Command::new(BIN);
    cmd.arg("--config")
        .arg(&file)
        .env_remove("CONTRACTLENS_DATABASE_URL")
        .env("CONTRACTLENS_LOG_FORMAT", "json")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let log = Arc::new(Mutex::new(vec![]));
    let err = child.stderr.take().unwrap();
    let l2 = log.clone();
    std::thread::spawn(move || {
        for line in BufReader::new(err).lines().map_while(Result::ok) {
            l2.lock().unwrap().push(line);
        }
    });
    Server { child, log, port }
}

impl Server {
    fn logs(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
    fn wait_log(&self, needle: &str, secs: u64) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if self.logs().iter().any(|l| l.contains(needle)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("no log line with {needle:?}: {:#?}", self.logs());
    }
    fn signal(&self, sig: &str) {
        let ok = Command::new("sh")
            .args(["-c", &format!("kill -{sig} {}", self.child.id())])
            .status()
            .unwrap();
        assert!(ok.success());
    }
    fn wait_exit(&mut self, secs: u64) -> Option<i32> {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if let Some(s) = self.child.try_wait().unwrap() {
                return Some(s.code().unwrap_or(-1));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        None
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

/// Plain HTTP/1.1 request; returns (status, headers + body text).
fn http(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> (u16, String) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(b) = body {
        req.push_str(&format!(
            "content-type: application/json\r\ncontent-length: {}\r\n",
            b.len()
        ));
    }
    req.push_str("\r\n");
    if let Some(b) = body {
        req.push_str(b);
    }
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let status = out
        .split(' ')
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    (status, out)
}

fn wait_http(port: u16) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("server did not listen on {port}");
}

fn token_cfg(token: &str) -> Value {
    json!({"mode": "team", "auth": {"tokens": [{"principal": "admin", "operator": true, "sha256": contractlens_server::auth::token_hash(token)}]}})
}

#[test]
fn team_mode_refuses_plain_http_beyond_loopback() {
    let d = tmp("plain");
    let mut cfg = token_cfg("t");
    cfg["bind"] = json!(format!("0.0.0.0:{}", free_port()));
    let mut s = start(&d, cfg, &[]);
    assert_eq!(s.wait_exit(20), Some(5));
    let logs = s.logs().join("\n");
    assert!(
        logs.contains("plain HTTP") && logs.contains("terminatedBy"),
        "{logs}"
    );
    // Declaring the proxy that terminates TLS lets it start.
    let mut cfg = token_cfg("t");
    let port = free_port();
    cfg["bind"] = json!(format!("0.0.0.0:{port}"));
    cfg["tls"] = json!({"terminatedBy": "proxy"});
    let s = start(&d, cfg, &[]);
    wait_http(port);
    let (code, _) = http(port, "GET", "/health", &[], None);
    assert_eq!(code, 200);
    drop(s);
}

#[test]
fn logs_are_json_lines_carrying_the_request_id_and_trace() {
    let d = tmp("logs");
    let s = start(&d, token_cfg("admin-token"), &[]);
    wait_http(s.port);
    let tp = "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01";
    let (code, resp) = http(
        s.port,
        "POST",
        "/v1/projects",
        &[
            ("authorization", "Bearer admin-token"),
            ("x-request-id", "req-canary-42"),
            ("traceparent", tp),
        ],
        Some(r#"{"name":"logged"}"#),
    );
    assert_eq!(code, 201, "{resp}");
    assert!(
        resp.to_ascii_lowercase()
            .contains("x-request-id: req-canary-42"),
        "{resp}"
    );
    assert!(
        resp.contains("4bf92f3577b34da6a3ce929d0e0e4736"),
        "the trace id is propagated: {resp}"
    );
    s.wait_log("req-canary-42", 10);
    let line = s
        .logs()
        .into_iter()
        .find(|l| l.contains("req-canary-42"))
        .unwrap();
    let v: Value = serde_json::from_str(&line).expect("JSON log line");
    assert_eq!(v["span"]["request_id"], "req-canary-42", "{v}");
    assert_eq!(
        v["span"]["trace_id"], "4bf92f3577b34da6a3ce929d0e0e4736",
        "{v}"
    );
    assert_eq!(v["route"], "/v1/projects", "{v}");
    assert_eq!(v["status"], 201, "{v}");
    assert!(
        !line.contains("admin-token") && !line.contains("logged"),
        "no tokens or bodies in logs: {line}"
    );
    // A failed request logs its request id too; the client gets the same id in the problem.
    let (code, resp) = http(
        s.port,
        "GET",
        "/v1/projects",
        &[("authorization", "Bearer wrong")],
        None,
    );
    assert_eq!(code, 401);
    let rid = resp
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("x-request-id: ")
                .map(|r| r.trim().to_string())
        })
        .unwrap();
    s.wait_log(&rid, 10);
    assert!(!s.logs().join("\n").contains("Bearer wrong"));
}

#[test]
fn sigterm_drains_and_exits_cleanly_and_probes_follow_the_heartbeat() {
    let d = tmp("sigterm");
    let hb = d.join("heartbeat");
    let mut cfg = token_cfg("admin-token");
    cfg["heartbeatFile"] = json!(hb.to_string_lossy());
    let mut s = start(&d, cfg, &[]);
    wait_http(s.port);
    let t = Instant::now();
    while !hb.exists() && t.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(50));
    }
    let probe = |args: &[&str]| {
        Command::new(BIN)
            .arg("probe")
            .args(args)
            .arg(&hb)
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .code()
    };
    assert_eq!(probe(&[]), Some(0));
    assert_eq!(probe(&["--ready"]), Some(0));
    let (code, body) = http(s.port, "GET", "/ready", &[], None);
    assert_eq!(code, 200, "{body}");
    let http_probe = |path: &str| {
        Command::new(BIN)
            .args(["probe", "--http", &format!("127.0.0.1:{}{path}", s.port)])
            .stderr(Stdio::null())
            .status()
            .unwrap()
            .code()
    };
    assert_eq!(http_probe("/health"), Some(0));
    assert_eq!(http_probe("/ready"), Some(0));
    assert_eq!(http_probe("/v1/projects"), Some(1), "401 is not healthy");
    s.signal("TERM");
    assert_eq!(s.wait_exit(30), Some(0), "{:#?}", s.logs());
    let logs = s.logs().join("\n");
    assert!(
        logs.contains("SIGTERM") && logs.contains("shutdown complete"),
        "{logs}"
    );
    // The last heartbeat recorded the drain: readiness fails, liveness depends on age.
    assert_eq!(probe(&["--ready"]), Some(1));
}

#[test]
fn tls_listener_serves_https() {
    let d = tmp("tls");
    let ck = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let cert = d.join("cert.pem");
    let key = d.join("key.pem");
    std::fs::write(&cert, ck.cert.pem()).unwrap();
    std::fs::write(&key, ck.signing_key.serialize_pem()).unwrap();
    let mut cfg = token_cfg("admin-token");
    let port = free_port();
    cfg["bind"] = json!(format!("0.0.0.0:{port}"));
    cfg["tls"] = json!({"certFile": cert.to_string_lossy(), "keyFile": key.to_string_lossy()});
    let s = start(&d, cfg, &[]);
    wait_http(port);
    s.wait_log("https", 10);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let body = rt.block_on(async {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut roots = rustls::RootCertStore::empty();
        roots.add(ck.cert.der().clone()).unwrap();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(config));
        let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let mut tls = connector.connect(name, tcp).await.unwrap();
        tls.write_all(b"GET /v1/projects HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer admin-token\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut out = vec![];
        let _ = tls.read_to_end(&mut out).await;
        String::from_utf8_lossy(&out).to_string()
    });
    assert!(body.starts_with("HTTP/1.1 200"), "{body}");
    assert!(body.contains("\"items\""), "{body}");
    // Plain HTTP on the TLS port gets no HTTP answer.
    let (code, _) = http(port, "GET", "/health", &[], None);
    assert_ne!(code, 200);
}

#[test]
fn secrets_come_from_files_not_the_environment() {
    let d = tmp("files");
    let tokens = d.join("tokens");
    std::fs::write(
        &tokens,
        format!(
            "admin:{}:operator\n",
            contractlens_server::auth::token_hash("file-token")
        ),
    )
    .unwrap();
    let s = start(
        &d,
        json!({"mode": "team"}),
        &[("CONTRACTLENS_TOKENS_FILE", tokens.to_str().unwrap())],
    );
    wait_http(s.port);
    let (code, _) = http(
        s.port,
        "GET",
        "/v1/projects",
        &[("authorization", "Bearer file-token")],
        None,
    );
    assert_eq!(code, 200);
    // Rotation: new file contents are picked up on SIGHUP, without a restart.
    std::fs::write(
        &tokens,
        format!(
            "admin:{}:operator\n",
            contractlens_server::auth::token_hash("next-token")
        ),
    )
    .unwrap();
    s.signal("HUP");
    s.wait_log("credentials reloaded", 10);
    let (code, _) = http(
        s.port,
        "GET",
        "/v1/projects",
        &[("authorization", "Bearer file-token")],
        None,
    );
    assert_eq!(code, 401);
    let (code, _) = http(
        s.port,
        "GET",
        "/v1/projects",
        &[("authorization", "Bearer next-token")],
        None,
    );
    assert_eq!(code, 200);
}

/// PostgreSQL credentials from files (`CONTRACTLENS_DATABASE_URL_FILE` and a password file
/// that keeps the secret out of the URL). Needs CONTRACTLENS_TEST_DATABASE_URL.
#[test]
fn postgres_credentials_from_files() {
    let Ok(url) = std::env::var("CONTRACTLENS_TEST_DATABASE_URL") else {
        eprintln!("skipped: CONTRACTLENS_TEST_DATABASE_URL not set");
        return;
    };
    let d = tmp("pgfile");
    // postgres://user:password@host/db -> URL without the password + a password file.
    let (head, rest) = url.split_once("://").unwrap();
    let (userinfo, host) = rest.rsplit_once('@').unwrap();
    let (user, password) = userinfo.split_once(':').unwrap();
    let bare = format!("{head}://{user}@{host}");
    std::fs::write(d.join("url"), &bare).unwrap();
    std::fs::write(d.join("pw"), format!("{password}\n")).unwrap();
    let s = start(
        &d,
        token_cfg("admin-token"),
        &[
            (
                "CONTRACTLENS_DATABASE_URL_FILE",
                d.join("url").to_str().unwrap(),
            ),
            (
                "CONTRACTLENS_DATABASE_PASSWORD_FILE",
                d.join("pw").to_str().unwrap(),
            ),
        ],
    );
    wait_http(s.port);
    s.wait_log("postgres", 20);
    let (code, body) = http(s.port, "GET", "/ready", &[], None);
    assert_eq!(code, 200, "{body}");
    assert!(
        !s.logs().join("\n").contains(password),
        "the password never reaches the logs"
    );
    // `migrate` uses the same configuration.
    let file = d.join("server.json");
    let st = Command::new(BIN)
        .args(["migrate", "--config"])
        .arg(&file)
        .env("CONTRACTLENS_DATABASE_URL_FILE", d.join("url"))
        .env("CONTRACTLENS_DATABASE_PASSWORD_FILE", d.join("pw"))
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert!(st.success());
}
