//! Shared server state, configuration, CAS and audit helpers.
use crate::auth::{AuthConfig, Authenticator, Principal};
use crate::db::{Db, new_id, now_ms};
use crate::problem::{ApiResult, Problem};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::{Mutex, RwLock};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    /// `personal` (loopback only, implicit local owner) or `team` (tokens / OIDC required).
    #[serde(default = "personal")]
    pub mode: String,
    #[serde(default = "bind")]
    pub bind: String,
    /// `api`, `worker` or `all`. Separate `api` and `worker` processes share state through
    /// PostgreSQL only (`databaseUrl`); the file store belongs to one `all` process.
    #[serde(default = "all")]
    pub role: String,
    #[serde(default = "data")]
    pub data_dir: String,
    /// PostgreSQL URL for team metadata (file store when absent).
    #[serde(default)]
    pub database_url: Option<String>,
    /// File holding the PostgreSQL password (keeps the secret out of the URL and the environment).
    #[serde(default)]
    pub database_password_file: Option<String>,
    #[serde(default)]
    pub auth: AuthConfig,
    /// Hex Ed25519 key file used to sign bundles.
    #[serde(default)]
    pub signing_key_file: Option<String>,
    /// AI worker base URL (provider off unless set and the project consents).
    #[serde(default)]
    pub ai_worker_url: Option<String>,
    /// File holding the AI worker's shared bearer token (its `CONTRACTLENS_AI_TOKEN_FILE`).
    #[serde(default)]
    pub ai_worker_token_file: Option<String>,
    /// Shared secret for signed webhooks (read from a secret file, not inline).
    #[serde(default)]
    pub webhook_secret_file: Option<String>,
    /// Directory of per-project webhook secrets: a webhook binding's `secretRef` names a
    /// file in its project's subdirectory `<dir>/<projectId>/` (secrets are never sent
    /// through the API, and a project cannot reference another project's secret).
    #[serde(default)]
    pub webhook_secrets_dir: Option<String>,
    #[serde(default = "workers")]
    pub workers: usize,
    #[serde(default = "max_jobs")]
    pub max_queued_jobs_per_project: usize,
    #[serde(default = "body")]
    pub max_body_bytes: usize,
    /// Content-addressed store: a directory (default `<dataDir>/cas`) or an S3 bucket.
    #[serde(default)]
    pub cas: crate::cas::CasConfig,
    /// Retention defaults and limits, maintenance schedule and housekeeping windows.
    #[serde(default)]
    pub retention: crate::retention::RetentionConfig,
    /// Job lease in milliseconds: a job whose worker stops renewing it is reclaimed after this.
    #[serde(default = "lease")]
    pub lease_ms: u64,
    /// On SIGTERM, how long running jobs may still finish before their leases are released.
    #[serde(default = "drain")]
    pub drain_timeout_ms: u64,
    /// Heartbeat file for container liveness/readiness probes (`contractlens-server probe`).
    #[serde(default)]
    pub heartbeat_file: Option<String>,
    #[serde(default)]
    pub tls: crate::lifecycle::TlsConfig,
    #[serde(default)]
    pub telemetry: crate::telemetry::TelemetryConfig,
    #[serde(default)]
    pub quotas: crate::quota::QuotaConfig,
    /// Plugins the operator installed (CL-FR-35), as in `contractlens.yaml`: directory, pinned
    /// module digest and granted capabilities. There is no API to add one, and the server does
    /// not start with a plugin that does not match its pin.
    #[serde(default)]
    pub plugins: std::collections::BTreeMap<String, contractlens_engine::project::PluginPin>,
}

fn personal() -> String {
    "personal".into()
}
fn bind() -> String {
    "127.0.0.1:8080".into()
}
fn all() -> String {
    "all".into()
}
fn data() -> String {
    "data".into()
}
fn workers() -> usize {
    2
}
fn max_jobs() -> usize {
    50
}
fn body() -> usize {
    8 * 1024 * 1024
}
fn lease() -> u64 {
    120_000
}
fn drain() -> u64 {
    60_000
}

impl Config {
    /// The PostgreSQL password from `databasePasswordFile` (None: the URL carries it).
    pub fn database_password(&self) -> Result<Option<String>, String> {
        self.database_password_file
            .as_ref()
            .map(|f| {
                std::fs::read_to_string(f)
                    .map(|t| t.trim().to_string())
                    .map_err(|e| format!("{f}: {e}"))
            })
            .transpose()
    }
}

impl Default for Config {
    fn default() -> Self {
        serde_json::from_value(json!({})).expect("defaults")
    }
}

pub struct AppState {
    pub cfg: Config,
    pub db: Db,
    pub auth: Authenticator,
    pub cas: crate::cas::Cas,
    /// Writers hold the shared side while they pin and write a CAS object; the collector
    /// holds the exclusive side while it re-checks and deletes one (same-process race).
    pub cas_lock: RwLock<()>,
    pub cancels: Mutex<HashMap<String, Arc<AtomicBool>>>,
    pub signing_key: Option<contractlens_compile::bundle::SigningKey>,
    pub webhook_secret: Option<Vec<u8>>,
    /// Bearer token sent to the AI worker (None: no Authorization header).
    pub ai_worker_token: Option<String>,
    pub worker_id: String,
    pub solver: Option<contractlens_verify::Solver>,
    pub http: reqwest::Client,
    pub lifecycle: crate::lifecycle::Lifecycle,
    pub plugins: crate::plugins::Plugins,
}

pub type St = Arc<AppState>;

impl AppState {
    pub async fn new(cfg: Config) -> Result<AppState, String> {
        let data = PathBuf::from(&cfg.data_dir);
        if !["api", "worker", "all"].contains(&cfg.role.as_str()) {
            return Err(format!("unknown role '{}' (api, worker or all)", cfg.role));
        }
        if cfg.role != "all" && cfg.database_url.is_none() {
            return Err(format!(
                "role '{}' needs PostgreSQL (databaseUrl): the file store is private to one process, so a separate API or worker process would never see the other's jobs; run role all, or configure databaseUrl",
                cfg.role
            ));
        }
        cfg.retention.validate()?;
        let db = match &cfg.database_url {
            #[cfg(feature = "postgres")]
            Some(u) => {
                let pw = cfg.database_password()?;
                Db::Pg(crate::db::PgDb::connect(u, pw.as_deref()).await?)
            }
            #[cfg(not(feature = "postgres"))]
            Some(_) => return Err("built without PostgreSQL support".into()),
            None => Db::file(&data.join("meta"))?,
        };
        let personal = cfg.mode == "personal";
        if !personal && cfg.mode != "team" {
            return Err(format!("unknown mode '{}'", cfg.mode));
        }
        if personal {
            let addr: std::net::SocketAddr = cfg.bind.parse().map_err(|e| format!("bind: {e}"))?;
            if !addr.ip().is_loopback() {
                return Err("personal mode only binds to loopback; use mode: team with authentication for network access".into());
            }
        } else if cfg.auth.tokens.is_empty()
            && cfg.auth.tokens_file.is_none()
            && cfg.auth.oidc.is_none()
        {
            return Err("team mode requires tokens or OIDC".into());
        }
        crate::lifecycle::check_transport(&cfg)?;
        let auth = Authenticator::new(personal, cfg.auth.clone())?;
        let signing_key = match &cfg.signing_key_file {
            Some(f) => Some(contractlens_compile::bundle::signing_key_from_hex(
                &std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?,
            )?),
            None => None,
        };
        let webhook_secret = match &cfg.webhook_secret_file {
            Some(f) => Some(
                std::fs::read_to_string(f)
                    .map_err(|e| format!("{f}: {e}"))?
                    .trim()
                    .as_bytes()
                    .to_vec(),
            ),
            None => None,
        };
        let ai_worker_token = match &cfg.ai_worker_token_file {
            Some(f) => Some(
                std::fs::read_to_string(f)
                    .map_err(|e| format!("{f}: {e}"))?
                    .trim()
                    .to_string(),
            )
            .filter(|t| !t.is_empty()),
            None => None,
        };
        let plugins = crate::plugins::load(&cfg.plugins)?;
        let cas = crate::cas::Cas::open(&cfg.cas, &data).await?;
        Ok(AppState {
            db,
            auth,
            cas,
            cas_lock: RwLock::new(()),
            cancels: Mutex::new(HashMap::new()),
            signing_key,
            webhook_secret,
            ai_worker_token,
            worker_id: new_id("wrk"),
            solver: contractlens_engine::solver(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(60))
                .build()
                .map_err(|e| e.to_string())?,
            lifecycle: Default::default(),
            plugins,
            cfg,
        })
    }

    /// Store a blob in the CAS; returns its `sha256:` digest. The document that references
    /// the digest (under a `*Ref`, `*Refs` or `sha256` key) must be stored within the CAS
    /// grace period (`retention.casGraceSecs`), or the collector may take the object.
    ///
    /// The digest is pinned before the object is checked or written: a collector deleting
    /// the same digest makes the pin wait, and the object is then written again.
    pub async fn cas_put(&self, bytes: &[u8]) -> ApiResult<String> {
        let d = contractlens_core::digest::sha256(bytes);
        let _shared = self.cas_lock.read().await;
        self.db
            .cas_pin(&d, bytes.len() as u64, now_ms())
            .await
            .map_err(Problem::internal)?;
        self.cas.put(&d, bytes).await.map_err(Problem::internal)?;
        Ok(d)
    }

    /// The verified bytes of a CAS object: 404 when absent, INTERNAL_ERROR (never the bytes)
    /// when they do not match the digest.
    pub async fn cas_get(&self, digest: &str) -> ApiResult<Vec<u8>> {
        use crate::cas::CasError;
        match self.cas.get(digest).await {
            Ok(b) => Ok(b),
            Err(CasError::NotFound) => Err(Problem::not_found()),
            Err(e @ CasError::Corrupt) => Err(Problem::internal(format!("{e}: {digest}"))),
            Err(e) => Err(Problem::internal(e)),
        }
    }

    pub async fn audit(
        &self,
        project: &str,
        who: &Principal,
        action: &str,
        target: &str,
        details: Value,
    ) -> ApiResult<()> {
        let id = new_id("aud");
        let doc = json!({"id": id, "projectId": project, "at": now_ms(), "principal": who.id, "action": action, "target": target, "details": details});
        self.db
            .put("audit", &id, project, &doc)
            .await
            .map_err(Problem::internal)
    }
}
