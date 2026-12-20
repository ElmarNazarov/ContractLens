//! Durable metadata store. Documents are typed JSON objects keyed by (kind, id) and scoped by
//! project. Two backends: a local file store (personal mode) and PostgreSQL (team mode).
//! Job leases, ordered per-job events, idempotency records, webhook deliveries, the
//! transactional outbox, CAS pins and the audit log live here as well.
//!
//! The file store belongs to one process: it keeps everything in memory and takes an
//! exclusive lock on its directory, so a second process (a separate worker, a second
//! replica on the same volume) is refused instead of silently missing jobs. Several
//! processes need PostgreSQL, whose schema is versioned in [`crate::migrate`].
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

pub type DbResult<T> = Result<T, String>;

/// Time-ordered ids: 12 hex digits of milliseconds + 8 random hex digits.
pub fn new_id(prefix: &str) -> String {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let r = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}_{ms:012x}{}", &r[..8])
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone)]
pub enum Db {
    File(Arc<FileDb>),
    #[cfg(feature = "postgres")]
    Pg(PgDb),
}

pub struct FileDb {
    root: PathBuf,
    state: Mutex<FileState>,
    /// Exclusive lock on `<root>/.lock`, held while the store is open.
    lock: std::fs::File,
}

impl Drop for FileDb {
    /// Release the lock explicitly: a child process being spawned at this moment (a solver)
    /// briefly shares the descriptor, and closing ours would leave the store locked until
    /// the child has started.
    fn drop(&mut self) {
        let _ = self.lock.unlock();
    }
}

#[derive(Default)]
struct FileState {
    objects: BTreeMap<(String, String), (String, Value)>,
    events: BTreeMap<String, Vec<Value>>,
    /// scope -> (request hash, reserved object id, reserved at in ms).
    idem: BTreeMap<String, (String, String, u64)>,
    deliveries: BTreeMap<String, u64>,
    outbox: Vec<OutboxEntry>,
    /// CAS digest -> last write in ms (in memory: a write and the document that references
    /// it cannot be separated by a restart of this single process).
    pins: BTreeMap<String, u64>,
}

fn write_atomic(p: &Path, bytes: &[u8]) -> DbResult<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("tmp");
    let res = (|| -> std::io::Result<()> {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, p)
    })();
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res.map_err(|e| e.to_string())
}

fn safe(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

impl FileDb {
    pub fn open(root: &Path) -> DbResult<FileDb> {
        std::fs::create_dir_all(root.join("objects")).map_err(|e| e.to_string())?;
        let lock = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join(".lock"))
            .map_err(|e| e.to_string())?;
        if lock.try_lock().is_err() {
            return Err(format!(
                "the file metadata store {} is open in another process; run one process (role all) per data directory, or use PostgreSQL (databaseUrl) for several",
                root.display()
            ));
        }
        let mut st = FileState::default();
        let od = root.join("objects");
        for k in std::fs::read_dir(&od).map_err(|e| e.to_string())?.flatten() {
            let kind = k.file_name().to_string_lossy().to_string();
            for f in std::fs::read_dir(k.path())
                .map_err(|e| e.to_string())?
                .flatten()
            {
                let name = f.file_name().to_string_lossy().to_string();
                let Some(id) = name.strip_suffix(".json") else {
                    continue;
                };
                let v: Value =
                    serde_json::from_slice(&std::fs::read(f.path()).map_err(|e| e.to_string())?)
                        .map_err(|e| format!("{name}: {e}"))?;
                let project = v
                    .get("projectId")
                    .and_then(|p| p.as_str())
                    .unwrap_or("")
                    .to_string();
                st.objects
                    .insert((kind.clone(), id.to_string()), (project, v));
            }
        }
        let ed = root.join("events");
        if let Ok(rd) = std::fs::read_dir(&ed) {
            for f in rd.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                let Some(job) = name.strip_suffix(".jsonl") else {
                    continue;
                };
                let text = std::fs::read_to_string(f.path()).map_err(|e| e.to_string())?;
                let evs = text
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .filter_map(|l| serde_json::from_str(l).ok())
                    .collect();
                st.events.insert(job.to_string(), evs);
            }
        }
        if let Ok(b) = std::fs::read(root.join("idempotency.json")) {
            st.idem = serde_json::from_slice(&b).unwrap_or_else(|_| {
                // Records written before reservations carried a time: treat them as old.
                serde_json::from_slice::<BTreeMap<String, (String, String)>>(&b)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(k, (h, r))| (k, (h, r, 0)))
                    .collect()
            });
        }
        if let Ok(b) = std::fs::read(root.join("deliveries.json")) {
            st.deliveries = serde_json::from_slice(&b).unwrap_or_default();
        }
        if let Ok(b) = std::fs::read(root.join("outbox.json")) {
            st.outbox = serde_json::from_slice(&b).map_err(|e| format!("outbox.json: {e}"))?;
        }
        Ok(FileDb {
            root: root.to_path_buf(),
            state: Mutex::new(st),
            lock,
        })
    }
}

#[cfg(feature = "postgres")]
#[derive(Clone)]
pub struct PgDb {
    pool: sqlx::PgPool,
}

/// The JSONB query copy of a document: NUL (rejected by JSONB) becomes U+FFFD. Only `doc`
/// is ever read back.
#[cfg(feature = "postgres")]
fn query_copy(v: &Value) -> Value {
    match v {
        Value::String(s) if s.contains('\0') => Value::String(s.replace('\0', "\u{fffd}")),
        Value::Array(a) => Value::Array(a.iter().map(query_copy).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.replace('\0', "\u{fffd}"), query_copy(v)))
                .collect(),
        ),
        other => other.clone(),
    }
}

#[cfg(feature = "postgres")]
fn parse_doc(text: &str) -> DbResult<Value> {
    serde_json::from_str(text).map_err(|e| format!("stored document: {e}"))
}

#[cfg(feature = "postgres")]
async fn pg_put(
    c: &mut sqlx::PgConnection,
    kind: &str,
    id: &str,
    project: &str,
    body: &Value,
) -> DbResult<()> {
    let text = serde_json::to_string(body).map_err(|e| e.to_string())?;
    sqlx::query("INSERT INTO cl_objects (kind, id, project, body, doc) VALUES ($1, $2, $3, $4, $5) ON CONFLICT (kind, id) DO UPDATE SET body = EXCLUDED.body, doc = EXCLUDED.doc, project = EXCLUDED.project, updated_at = now()")
        .bind(kind)
        .bind(id)
        .bind(project)
        .bind(sqlx::types::Json(query_copy(body)))
        .bind(text)
        .execute(c)
        .await
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Lock id serializing job claims, so the per-project running cap holds across workers.
#[cfg(feature = "postgres")]
const CLAIM_LOCK: i64 = 0x434c_434c_4149; // "CLCLAI"

#[cfg(feature = "postgres")]
impl PgDb {
    /// Connect and migrate. `password` (from a secret file) overrides any password in the
    /// URL, so the URL itself can stay free of credentials.
    pub async fn connect(url: &str, password: Option<&str>) -> DbResult<PgDb> {
        let pool = Self::open(url, password, 10).await?;
        crate::migrate::migrate(&pool).await?;
        Ok(PgDb { pool })
    }

    /// A pool without migrating (`contractlens-server migrate`).
    pub async fn pool_only(url: &str, password: Option<&str>) -> DbResult<sqlx::PgPool> {
        Self::open(url, password, 2).await
    }

    async fn open(url: &str, password: Option<&str>, max: u32) -> DbResult<sqlx::PgPool> {
        let mut opts: sqlx::postgres::PgConnectOptions =
            url.parse().map_err(|e: sqlx::Error| {
                format!(
                    "postgres: invalid databaseUrl: {}",
                    crate::telemetry::redact(&e.to_string())
                )
            })?;
        if let Some(pw) = password {
            opts = opts.password(pw);
        }
        sqlx::postgres::PgPoolOptions::new()
            .max_connections(max)
            .connect_with(opts)
            .await
            .map_err(|e| format!("postgres: {}", crate::telemetry::redact(&e.to_string())))
    }

    pub fn pool(&self) -> &sqlx::PgPool {
        &self.pool
    }
}

fn kind_of(id: &str) -> &str {
    id.split('_').next().unwrap_or("")
}

impl Db {
    pub fn file(root: &Path) -> DbResult<Db> {
        Ok(Db::File(Arc::new(FileDb::open(root)?)))
    }

    pub fn backend(&self) -> &'static str {
        match self {
            Db::File(_) => "file",
            #[cfg(feature = "postgres")]
            Db::Pg(_) => "postgres",
        }
    }

    pub async fn put(&self, kind: &str, id: &str, project: &str, body: &Value) -> DbResult<()> {
        if !safe(kind) || !safe(id) {
            return Err("unsafe identifier".into());
        }
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                write_atomic(
                    &f.root.join("objects").join(kind).join(format!("{id}.json")),
                    &serde_json::to_vec_pretty(body).map_err(|e| e.to_string())?,
                )?;
                st.objects
                    .insert((kind.into(), id.into()), (project.into(), body.clone()));
                Ok(())
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut c = p.pool.acquire().await.map_err(|e| e.to_string())?;
                pg_put(&mut c, kind, id, project, body).await
            }
        }
    }

    pub async fn get(&self, kind: &str, id: &str) -> DbResult<Option<Value>> {
        if !safe(id) || kind_of(id) != kind_prefix(kind) {
            return Ok(None);
        }
        match self {
            Db::File(f) => Ok(f
                .state
                .lock()
                .await
                .objects
                .get(&(kind.to_string(), id.to_string()))
                .map(|x| x.1.clone())),
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r: Option<(String,)> = sqlx::query_as(
                    "SELECT COALESCE(doc, body::text) FROM cl_objects WHERE kind = $1 AND id = $2",
                )
                .bind(kind)
                .bind(id)
                .fetch_optional(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                r.map(|x| parse_doc(&x.0)).transpose()
            }
        }
    }

    /// Objects of `kind` in `project` (all projects if `project` is None), ordered by id,
    /// strictly after the cursor id.
    pub async fn list(
        &self,
        kind: &str,
        project: Option<&str>,
        after: Option<&str>,
        limit: usize,
    ) -> DbResult<Vec<Value>> {
        match self {
            Db::File(f) => {
                let st = f.state.lock().await;
                Ok(st
                    .objects
                    .range((kind.to_string(), after.unwrap_or("").to_string())..)
                    .filter(|((k, id), _)| k == kind && after.is_none_or(|a| id.as_str() > a))
                    .filter(|(_, (p, _))| project.is_none_or(|x| x == p))
                    .take(limit)
                    .map(|(_, (_, v))| v.clone())
                    .collect())
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let rows: Vec<(String,)> = sqlx::query_as(
                    "SELECT COALESCE(doc, body::text) FROM cl_objects WHERE kind = $1 AND ($2::text IS NULL OR project = $2) AND id > $3 ORDER BY id LIMIT $4",
                )
                .bind(kind)
                .bind(project)
                .bind(after.unwrap_or(""))
                .bind(limit as i64)
                .fetch_all(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                rows.into_iter().map(|r| parse_doc(&r.0)).collect()
            }
        }
    }

    pub async fn append_event(&self, job: &str, mut body: Value) -> DbResult<u64> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let evs = st.events.entry(job.to_string()).or_default();
                let seq = evs.len() as u64 + 1;
                body["seq"] = seq.into();
                let p = f.root.join("events").join(format!("{job}.jsonl"));
                std::fs::create_dir_all(p.parent().expect("dir")).map_err(|e| e.to_string())?;
                use std::io::Write;
                let mut fh = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&p)
                    .map_err(|e| e.to_string())?;
                writeln!(
                    fh,
                    "{}",
                    serde_json::to_string(&body).map_err(|e| e.to_string())?
                )
                .map_err(|e| e.to_string())?;
                evs.push(body);
                Ok(seq)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                // Serialize appends per job: MAX(seq)+1 under READ COMMITTED races otherwise.
                sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
                    .bind(job)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                let (seq,): (i64,) = sqlx::query_as(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM cl_events WHERE job = $1",
                )
                .bind(job)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                body["seq"] = seq.into();
                sqlx::query("INSERT INTO cl_events (job, seq, body) VALUES ($1, $2, $3)")
                    .bind(job)
                    .bind(seq)
                    .bind(sqlx::types::Json(&body))
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                tx.commit().await.map_err(|e| e.to_string())?;
                Ok(seq as u64)
            }
        }
    }

    pub async fn events(&self, job: &str, after: u64) -> DbResult<Vec<Value>> {
        match self {
            Db::File(f) => Ok(f
                .state
                .lock()
                .await
                .events
                .get(job)
                .map(|e| e.iter().skip(after as usize).cloned().collect())
                .unwrap_or_default()),
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let rows: Vec<(sqlx::types::Json<Value>,)> = sqlx::query_as(
                    "SELECT body FROM cl_events WHERE job = $1 AND seq > $2 ORDER BY seq",
                )
                .bind(job)
                .bind(after as i64)
                .fetch_all(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                Ok(rows.into_iter().map(|r| r.0.0).collect())
            }
        }
    }

    /// Idempotency: returns Ok(Some((ref, age in ms))) for a replay with the same hash, Err on
    /// a different body under the same key, Ok(None) after recording a new key.
    pub async fn idempotency(
        &self,
        scope: &str,
        hash: &str,
        new_ref: &str,
    ) -> DbResult<Result<Option<(String, u64)>, ()>> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                if let Some((h, r, at)) = st.idem.get(scope) {
                    return Ok(if h == hash {
                        Ok(Some((r.clone(), now_ms().saturating_sub(*at))))
                    } else {
                        Err(())
                    });
                }
                st.idem
                    .insert(scope.into(), (hash.into(), new_ref.into(), now_ms()));
                write_atomic(
                    &f.root.join("idempotency.json"),
                    &serde_json::to_vec(&st.idem).map_err(|e| e.to_string())?,
                )?;
                Ok(Ok(None))
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let ins = sqlx::query("INSERT INTO cl_idempotency (scope, hash, ref) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
                    .bind(scope)
                    .bind(hash)
                    .bind(new_ref)
                    .execute(&p.pool)
                    .await
                    .map_err(|e| e.to_string())?;
                if ins.rows_affected() == 1 {
                    return Ok(Ok(None));
                }
                let (h, r, age): (String, String, i64) = sqlx::query_as(
                    "SELECT hash, ref, GREATEST(0, (EXTRACT(EPOCH FROM (now() - created_at)) * 1000)::bigint) FROM cl_idempotency WHERE scope = $1",
                )
                .bind(scope)
                .fetch_one(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                Ok(if h == hash {
                    Ok(Some((r, age as u64)))
                } else {
                    Err(())
                })
            }
        }
    }

    /// Forget an idempotency record that still points at `reference` (the creation it
    /// reserved failed), so a retry with the same key is treated as a new request.
    pub async fn idempotency_release(&self, scope: &str, reference: &str) -> DbResult<()> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                if st.idem.get(scope).is_some_and(|(_, r, _)| r == reference) {
                    st.idem.remove(scope);
                    write_atomic(
                        &f.root.join("idempotency.json"),
                        &serde_json::to_vec(&st.idem).map_err(|e| e.to_string())?,
                    )?;
                }
                Ok(())
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                sqlx::query("DELETE FROM cl_idempotency WHERE scope = $1 AND ref = $2")
                    .bind(scope)
                    .bind(reference)
                    .execute(&p.pool)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(())
            }
        }
    }

    /// Re-point a dangling idempotency record (its object was never created) from `old` to
    /// `new`, reserving it again from now. Only a reservation at least `min_age_ms` old is
    /// taken over (a younger one may belong to a request still in flight); false if the
    /// record is younger or another request changed it first.
    pub async fn idempotency_replace(
        &self,
        scope: &str,
        old: &str,
        new: &str,
        min_age_ms: u64,
    ) -> DbResult<bool> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let Some((h, r, at)) = st.idem.get(scope).cloned() else {
                    return Ok(false);
                };
                let now = now_ms();
                if r != old || now.saturating_sub(at) < min_age_ms {
                    return Ok(false);
                }
                st.idem.insert(scope.into(), (h, new.into(), now));
                write_atomic(
                    &f.root.join("idempotency.json"),
                    &serde_json::to_vec(&st.idem).map_err(|e| e.to_string())?,
                )?;
                Ok(true)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r = sqlx::query(
                    "UPDATE cl_idempotency SET ref = $3, created_at = now() WHERE scope = $1 AND ref = $2 AND created_at <= now() - $4::bigint * interval '1 millisecond'",
                )
                .bind(scope)
                .bind(old)
                .bind(new)
                .bind(min_age_ms as i64)
                .execute(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                Ok(r.rows_affected() == 1)
            }
        }
    }

    /// Atomic read-modify-write of one document. `f` edits the current document and returns
    /// whether to store it; returns the stored document, or None when the object is missing
    /// or `f` declined (for example because a job lease changed owner).
    pub async fn update(
        &self,
        kind: &str,
        id: &str,
        f: impl FnOnce(&mut Value) -> bool + Send,
    ) -> DbResult<Option<Value>> {
        if !safe(kind) || !safe(id) {
            return Err("unsafe identifier".into());
        }
        match self {
            Db::File(fdb) => {
                let mut st = fdb.state.lock().await;
                let key = (kind.to_string(), id.to_string());
                let Some((project, mut v)) = st.objects.get(&key).cloned() else {
                    return Ok(None);
                };
                if !f(&mut v) {
                    return Ok(None);
                }
                write_atomic(
                    &fdb.root
                        .join("objects")
                        .join(kind)
                        .join(format!("{id}.json")),
                    &serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?,
                )?;
                st.objects.insert(key, (project, v.clone()));
                Ok(Some(v))
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                let row: Option<(String, String)> = sqlx::query_as(
                    "SELECT project, COALESCE(doc, body::text) FROM cl_objects WHERE kind = $1 AND id = $2 FOR UPDATE",
                )
                .bind(kind)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                let Some((project, text)) = row else {
                    return Ok(None);
                };
                let mut v = parse_doc(&text)?;
                if !f(&mut v) {
                    return Ok(None);
                }
                pg_put(&mut tx, kind, id, &project, &v).await?;
                tx.commit().await.map_err(|e| e.to_string())?;
                Ok(Some(v))
            }
        }
    }

    /// Record a webhook delivery id; false if it was already seen (replay).
    pub async fn record_delivery(&self, id: &str) -> DbResult<bool> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                if st.deliveries.contains_key(id) {
                    return Ok(false);
                }
                st.deliveries.insert(id.into(), now_ms());
                write_atomic(
                    &f.root.join("deliveries.json"),
                    &serde_json::to_vec(&st.deliveries).map_err(|e| e.to_string())?,
                )?;
                Ok(true)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r = sqlx::query("INSERT INTO cl_deliveries (id, received_at) VALUES ($1, $2) ON CONFLICT DO NOTHING").bind(id).bind(now_ms() as i64).execute(&p.pool).await.map_err(|e| e.to_string())?;
                Ok(r.rows_affected() == 1)
            }
        }
    }

    /// Atomically claim a job without a per-project running cap (see [`Db::claim_job_capped`]).
    pub async fn claim_job(&self, worker: &str, lease_ms: u64) -> DbResult<Option<Value>> {
        self.claim_job_capped(worker, lease_ms, usize::MAX).await
    }

    /// Atomically claim the next job fairly across projects (CL-NFR-15): among queued jobs
    /// (and running jobs whose lease expired), take one of the project with the fewest jobs
    /// running now, oldest first; skip projects already running `cap` jobs (or their
    /// `project_quota` override). A burst in one project cannot starve the others.
    pub async fn claim_job_capped(
        &self,
        worker: &str,
        lease_ms: u64,
        cap: usize,
    ) -> DbResult<Option<Value>> {
        let now = now_ms();
        let lease = serde_json::json!({"owner": worker, "expiresAt": now + lease_ms});
        let claim = |v: &mut Value| {
            if v["state"] == "running" {
                crate::metrics::lease_expired();
            }
            v["state"] = "running".into();
            v["lease"] = lease.clone();
            v["attempts"] = (v["attempts"].as_u64().unwrap_or(0) + 1).into();
            if v["startedAt"].is_null() {
                v["startedAt"] = now.into();
            }
        };
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let jobs = || {
                    st.objects
                        .range(("job".to_string(), String::new())..)
                        .take_while(|((k, _), _)| k == "job")
                };
                let mut live: BTreeMap<&str, usize> = BTreeMap::new();
                for (_, (p, v)) in jobs() {
                    if v["state"] == "running"
                        && v["lease"]["expiresAt"].as_u64().is_some_and(|e| e >= now)
                    {
                        *live.entry(p.as_str()).or_default() += 1;
                    }
                }
                let cap_of = |p: &str| {
                    st.objects
                        .get(&("project_quota".to_string(), crate::quota::quota_id(p)))
                        .and_then(|(_, q)| q["limits"]["maxRunningJobs"].as_u64())
                        .map_or(cap, |c| c as usize)
                };
                let hit = jobs()
                    .filter(|(_, (_, v))| {
                        v["state"] == "queued"
                            || (v["state"] == "running"
                                && v["lease"]["expiresAt"].as_u64().is_some_and(|e| e < now))
                    })
                    .filter_map(|(k, (p, v))| {
                        let n = live.get(p.as_str()).copied().unwrap_or(0);
                        (n < cap_of(p)).then_some((n, k, p, v))
                    })
                    .min_by(|a, b| (a.0, &a.1.1).cmp(&(b.0, &b.1.1)))
                    .map(|(_, k, p, v)| (k.clone(), p.clone(), v.clone()));
                let Some((key, project, mut v)) = hit else {
                    return Ok(None);
                };
                claim(&mut v);
                write_atomic(
                    &f.root
                        .join("objects")
                        .join("job")
                        .join(format!("{}.json", key.1)),
                    &serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?,
                )?;
                st.objects.insert(key, (project, v.clone()));
                Ok(Some(v))
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                sqlx::query("SELECT pg_advisory_xact_lock($1)")
                    .bind(CLAIM_LOCK)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                let row: Option<(String, String, String)> = sqlx::query_as(
                    "WITH live AS (SELECT project, count(*) AS n FROM cl_objects WHERE kind = 'job' AND body->>'state' = 'running' AND (body->'lease'->>'expiresAt')::bigint >= $1 GROUP BY project) \
                     SELECT o.id, o.project, COALESCE(o.doc, o.body::text) FROM cl_objects o \
                     LEFT JOIN live l ON l.project = o.project \
                     LEFT JOIN cl_objects q ON q.kind = 'project_quota' AND q.project = o.project \
                     WHERE o.kind = 'job' AND o.body->>'state' IN ('queued', 'running') \
                       AND (o.body->>'state' = 'queued' OR (o.body->'lease'->>'expiresAt')::bigint < $1) \
                       AND COALESCE(l.n, 0) < COALESCE((q.body->'limits'->>'maxRunningJobs')::bigint, $2) \
                     ORDER BY COALESCE(l.n, 0), o.id LIMIT 1 FOR UPDATE OF o SKIP LOCKED",
                )
                .bind(now as i64)
                .bind(i64::try_from(cap).unwrap_or(i64::MAX))
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                let Some((id, project, text)) = row else {
                    return Ok(None);
                };
                let mut v = parse_doc(&text)?;
                claim(&mut v);
                pg_put(&mut tx, "job", &id, &project, &v).await?;
                tx.commit().await.map_err(|e| e.to_string())?;
                Ok(Some(v))
            }
        }
    }

    /// Store a new queued job only if its project has fewer than `max_active` queued or
    /// running jobs, atomically (concurrent admissions cannot exceed the limit).
    /// The job's first events and their outbox entries are part of the same write.
    pub async fn insert_job_if_below(
        &self,
        doc: &Value,
        max_active: usize,
        events: Vec<Value>,
    ) -> DbResult<bool> {
        let id = doc["id"].as_str().unwrap_or("");
        let project = doc["projectId"].as_str().unwrap_or("");
        if !safe(id) {
            return Err("unsafe identifier".into());
        }
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let active = st
                    .objects
                    .range(("job".to_string(), String::new())..)
                    .take_while(|((k, _), _)| k == "job")
                    .filter(|(_, (p, v))| {
                        p == project && (v["state"] == "queued" || v["state"] == "running")
                    })
                    .count();
                if active >= max_active {
                    return Ok(false);
                }
                let path = f.object_path("job", id);
                let key = ("job".to_string(), id.to_string());
                write_atomic(
                    &path,
                    &serde_json::to_vec_pretty(doc).map_err(|e| e.to_string())?,
                )?;
                st.objects
                    .insert(key.clone(), (project.into(), doc.clone()));
                f.append_locked(&mut st, doc, events).inspect_err(|_| {
                    // The events could not be stored: undo the document write.
                    f.restore(&mut st, &path, key, None);
                })?;
                Ok(true)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                sqlx::query("SELECT pg_advisory_xact_lock(hashtext('cl-admit:' || $1))")
                    .bind(project)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                let (active,): (i64,) = sqlx::query_as(
                    "SELECT count(*) FROM cl_objects WHERE kind = 'job' AND project = $1 AND body->>'state' IN ('queued', 'running')",
                )
                .bind(project)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                if active as usize >= max_active {
                    return Ok(false);
                }
                pg_put(&mut tx, "job", id, project, doc).await?;
                pg_append_events(&mut tx, doc, events).await?;
                tx.commit().await.map_err(|e| e.to_string())?;
                Ok(true)
            }
        }
    }

    /// Job counts by (kind, state), instance-wide (metrics and worker pools).
    pub async fn job_counts(&self) -> DbResult<BTreeMap<(String, String), u64>> {
        match self {
            Db::File(f) => {
                let st = f.state.lock().await;
                let mut out = BTreeMap::new();
                for (_, (_, v)) in st
                    .objects
                    .range(("job".to_string(), String::new())..)
                    .take_while(|((k, _), _)| k == "job")
                {
                    let k = v["kind"].as_str().unwrap_or("").to_string();
                    let s = v["state"].as_str().unwrap_or("").to_string();
                    *out.entry((k, s)).or_default() += 1;
                }
                Ok(out)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let rows: Vec<(Option<String>, Option<String>, i64)> = sqlx::query_as(
                    "SELECT body->>'kind', body->>'state', count(*) FROM cl_objects WHERE kind = 'job' GROUP BY 1, 2",
                )
                .fetch_all(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                Ok(rows
                    .into_iter()
                    .map(|(k, s, n)| ((k.unwrap_or_default(), s.unwrap_or_default()), n as u64))
                    .collect())
            }
        }
    }

    /// Every object of `kind` in `project` (or all projects), read page by page: callers
    /// whose correctness depends on seeing all of them (drift invalidation) never stop at a
    /// fixed cap.
    pub async fn list_all(&self, kind: &str, project: Option<&str>) -> DbResult<Vec<Value>> {
        let page = LIST_PAGE.load(std::sync::atomic::Ordering::Relaxed).max(1);
        let mut out: Vec<Value> = vec![];
        loop {
            let after = out.last().and_then(|v| v["id"].as_str()).map(String::from);
            let chunk = self.list(kind, project, after.as_deref(), page).await?;
            let n = chunk.len();
            out.extend(chunk);
            if n < page {
                return Ok(out);
            }
        }
    }

    /// Atomic read-modify-write that starts from `{}` when the object does not exist yet.
    /// Returns the stored document, or None when `f` declined.
    pub async fn upsert(
        &self,
        kind: &str,
        id: &str,
        project: &str,
        f: impl FnOnce(&mut Value) -> bool + Send,
    ) -> DbResult<Option<Value>> {
        if !safe(kind) || !safe(id) {
            return Err("unsafe identifier".into());
        }
        match self {
            Db::File(fdb) => {
                let mut st = fdb.state.lock().await;
                let key = (kind.to_string(), id.to_string());
                let mut v = st
                    .objects
                    .get(&key)
                    .map(|x| x.1.clone())
                    .unwrap_or_else(|| serde_json::json!({}));
                if !f(&mut v) {
                    return Ok(None);
                }
                write_atomic(
                    &fdb.root
                        .join("objects")
                        .join(kind)
                        .join(format!("{id}.json")),
                    &serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?,
                )?;
                st.objects.insert(key, (project.into(), v.clone()));
                Ok(Some(v))
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                sqlx::query("INSERT INTO cl_objects (kind, id, project, body, doc) VALUES ($1, $2, $3, '{}'::jsonb, '{}') ON CONFLICT (kind, id) DO NOTHING")
                    .bind(kind)
                    .bind(id)
                    .bind(project)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                let (text,): (String,) = sqlx::query_as(
                    "SELECT COALESCE(doc, body::text) FROM cl_objects WHERE kind = $1 AND id = $2 FOR UPDATE",
                )
                .bind(kind)
                .bind(id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                let mut v = parse_doc(&text)?;
                if !f(&mut v) {
                    return Ok(None);
                }
                pg_put(&mut tx, kind, id, project, &v).await?;
                tx.commit().await.map_err(|e| e.to_string())?;
                Ok(Some(v))
            }
        }
    }

    /// Whether the store answers (readiness).
    pub async fn ping(&self) -> DbResult<()> {
        match self {
            Db::File(f) => {
                if f.root.join("objects").is_dir() {
                    Ok(())
                } else {
                    Err("metadata directory missing".into())
                }
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => sqlx::query("SELECT 1")
                .execute(&p.pool)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string()),
        }
    }
}

/// Page size of [`Db::list_all`] (adjustable so tests can exercise paging on small data).
pub static LIST_PAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(1000);

/// Id prefixes per kind (ids are self-describing so lookups by the wrong kind fail closed).
pub fn kind_prefix(kind: &str) -> &str {
    match kind {
        "project" => "prj",
        "schema" => "sch",
        "schema_revision" => "srev",
        "mapping" => "map",
        "mapping_revision" => "mrev",
        "mapping_version" => "mver",
        "job" => "job",
        "composition" => "cmp",
        "drift_check" => "drf",
        "bundle" => "bdl",
        "audit" => "aud",
        "webhook_event" => "whk",
        "webhook_binding" => "whb",
        "project_quota" => "pq",
        "service_principal" => "svp",
        "suggestion" => "sug",
        other => other,
    }
}

// ------------------------------------------------------------------ storage lifecycle
// Atomic state + event writes with the outbox (CL-NFR-16), deletion for retention and
// delete/revoke (CL-FR-37), housekeeping and CAS pins for the collector (CL-FR-38).

/// One outbound notification recorded in the same transaction as the state change it
/// announces. Delivered at least once; `dedup_key` lets a sink drop redeliveries.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OutboxEntry {
    pub id: u64,
    pub dedup_key: String,
    pub topic: String,
    pub body: Value,
    pub created_at: u64,
    #[serde(default)]
    pub delivered_at: Option<u64>,
    #[serde(default)]
    pub claimed_by: Option<String>,
    #[serde(default)]
    pub claim_until: Option<u64>,
    #[serde(default)]
    pub attempts: u32,
}

/// The outbox record of a job event: identifiers and state only, never inputs or results.
fn job_outbox(job: &Value, seq: u64, ev: &Value) -> (String, Value) {
    let id = job["id"].as_str().unwrap_or("");
    (
        format!("job:{id}:{seq}"),
        serde_json::json!({"jobId": id, "projectId": job["projectId"], "kind": job["kind"], "state": job["state"],
                           "event": ev["type"], "seq": seq, "at": ev["at"]}),
    )
}

/// A held maintenance lock: one retention/reaper run at a time across processes.
pub enum MaintenanceLock {
    File,
    /// A detached connection holding a session advisory lock; dropping it closes the
    /// connection, which releases the lock even if the run panics.
    #[cfg(feature = "postgres")]
    Pg(sqlx::PgConnection),
}

/// A CAS object locked for collection: its pin is verified old and locked, so a concurrent
/// write of the same digest waits until [`CasReap::commit`] (or a rollback on drop).
pub enum CasReap {
    File(String),
    #[cfg(feature = "postgres")]
    Pg(sqlx::Transaction<'static, sqlx::Postgres>, String),
}

impl CasReap {
    /// Forget the pin after the object was deleted from the store.
    pub async fn commit(self, db: &Db) -> DbResult<()> {
        match (self, db) {
            (CasReap::File(d), Db::File(f)) => {
                f.state.lock().await.pins.remove(&d);
                Ok(())
            }
            #[cfg(feature = "postgres")]
            (CasReap::Pg(mut tx, d), _) => {
                sqlx::query("DELETE FROM cl_cas WHERE digest = $1")
                    .bind(&d)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                tx.commit().await.map_err(|e| e.to_string())
            }
            #[allow(unreachable_patterns)]
            _ => Err("backend mismatch".into()),
        }
    }
}

impl FileDb {
    fn persist_outbox(&self, st: &FileState) -> DbResult<()> {
        write_atomic(
            &self.root.join("outbox.json"),
            &serde_json::to_vec(&st.outbox).map_err(|e| e.to_string())?,
        )
    }

    fn persist_idem(&self, st: &FileState) -> DbResult<()> {
        write_atomic(
            &self.root.join("idempotency.json"),
            &serde_json::to_vec(&st.idem).map_err(|e| e.to_string())?,
        )
    }

    fn persist_deliveries(&self, st: &FileState) -> DbResult<()> {
        write_atomic(
            &self.root.join("deliveries.json"),
            &serde_json::to_vec(&st.deliveries).map_err(|e| e.to_string())?,
        )
    }

    fn object_path(&self, kind: &str, id: &str) -> PathBuf {
        self.root
            .join("objects")
            .join(kind)
            .join(format!("{id}.json"))
    }

    /// Put a document back as it was before a write whose events failed (best effort).
    fn restore(
        &self,
        st: &mut FileState,
        path: &Path,
        key: (String, String),
        before: Option<(String, Value)>,
    ) {
        match before {
            Some((project, v)) => {
                if let Ok(bytes) = serde_json::to_vec_pretty(&v) {
                    let _ = write_atomic(path, &bytes);
                }
                st.objects.insert(key, (project, v));
            }
            None => {
                let _ = std::fs::remove_file(path);
                st.objects.remove(&key);
            }
        }
    }

    /// Append events to a job's log and the outbox (caller holds the state lock).
    fn append_locked(
        &self,
        st: &mut FileState,
        doc: &Value,
        evs: Vec<Value>,
    ) -> DbResult<Vec<u64>> {
        use std::io::Write;
        let job = doc["id"].as_str().unwrap_or("").to_string();
        let p = self.root.join("events").join(format!("{job}.jsonl"));
        std::fs::create_dir_all(p.parent().expect("dir")).map_err(|e| e.to_string())?;
        let mut fh = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)
            .map_err(|e| e.to_string())?;
        let mut seqs = vec![];
        let mut next_out = st.outbox.iter().map(|e| e.id).max().unwrap_or(0);
        for mut ev in evs {
            let log = st.events.entry(job.clone()).or_default();
            let seq = log.len() as u64 + 1;
            ev["seq"] = seq.into();
            writeln!(
                fh,
                "{}",
                serde_json::to_string(&ev).map_err(|e| e.to_string())?
            )
            .map_err(|e| e.to_string())?;
            let (key, body) = job_outbox(doc, seq, &ev);
            log.push(ev);
            if !st.outbox.iter().any(|e| e.dedup_key == key) {
                next_out += 1;
                st.outbox.push(OutboxEntry {
                    id: next_out,
                    dedup_key: key,
                    topic: "job.event".into(),
                    body,
                    created_at: now_ms(),
                    delivered_at: None,
                    claimed_by: None,
                    claim_until: None,
                    attempts: 0,
                });
            }
            seqs.push(seq);
        }
        fh.sync_all().map_err(|e| e.to_string())?;
        self.persist_outbox(st)?;
        Ok(seqs)
    }
}

#[cfg(feature = "postgres")]
async fn pg_append_events(
    tx: &mut sqlx::PgConnection,
    doc: &Value,
    evs: Vec<Value>,
) -> DbResult<Vec<u64>> {
    let job = doc["id"].as_str().unwrap_or("");
    let (mut seq,): (i64,) =
        sqlx::query_as("SELECT COALESCE(MAX(seq), 0) FROM cl_events WHERE job = $1")
            .bind(job)
            .fetch_one(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
    let mut seqs = vec![];
    for mut ev in evs {
        seq += 1;
        ev["seq"] = seq.into();
        sqlx::query("INSERT INTO cl_events (job, seq, body) VALUES ($1, $2, $3)")
            .bind(job)
            .bind(seq)
            .bind(sqlx::types::Json(&ev))
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        let (key, body) = job_outbox(doc, seq as u64, &ev);
        sqlx::query("INSERT INTO cl_outbox (dedup_key, topic, body, created_at) VALUES ($1, 'job.event', $2, $3) ON CONFLICT (dedup_key) DO NOTHING")
            .bind(key)
            .bind(sqlx::types::Json(body))
            .bind(now_ms() as i64)
            .execute(&mut *tx)
            .await
            .map_err(|e| e.to_string())?;
        seqs.push(seq as u64);
    }
    Ok(seqs)
}

#[cfg(feature = "postgres")]
#[allow(clippy::type_complexity)]
type OutboxRow = (
    i64,
    String,
    String,
    sqlx::types::Json<Value>,
    i64,
    Option<i64>,
    Option<String>,
    Option<i64>,
    i32,
);

#[cfg(feature = "postgres")]
fn outbox_row(r: OutboxRow) -> OutboxEntry {
    let (id, k, t, b, c, d, cb, cu, a) = r;
    OutboxEntry {
        id: id as u64,
        dedup_key: k,
        topic: t,
        body: b.0,
        created_at: c as u64,
        delivered_at: d.map(|x| x as u64),
        claimed_by: cb,
        claim_until: cu.map(|x| x as u64),
        attempts: a as u32,
    }
}

impl Db {
    /// Store a new job document together with its first events and their outbox entries in
    /// one transaction (no job without its `queued` event, no event without its job).
    pub async fn put_with_events(
        &self,
        kind: &str,
        id: &str,
        project: &str,
        body: &Value,
        events: Vec<Value>,
    ) -> DbResult<Vec<u64>> {
        if !safe(kind) || !safe(id) {
            return Err("unsafe identifier".into());
        }
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let path = f.object_path(kind, id);
                let key = (kind.to_string(), id.to_string());
                let before = st.objects.get(&key).cloned();
                write_atomic(
                    &path,
                    &serde_json::to_vec_pretty(body).map_err(|e| e.to_string())?,
                )?;
                st.objects
                    .insert(key.clone(), (project.into(), body.clone()));
                f.append_locked(&mut st, body, events).inspect_err(|_| {
                    // The events could not be stored: undo the document write.
                    f.restore(&mut st, &path, key, before);
                })
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                pg_put(&mut tx, kind, id, project, body).await?;
                let seqs = pg_append_events(&mut tx, body, events).await?;
                tx.commit().await.map_err(|e| e.to_string())?;
                Ok(seqs)
            }
        }
    }

    /// [`Db::update`] that also appends the events `ev` derives from the stored document,
    /// with their outbox entries, in the same transaction: a state change is never stored
    /// without its event or the other way round. Returns the document and the event
    /// sequence numbers, or None when the object is missing or `f` declined.
    pub async fn update_with_events(
        &self,
        kind: &str,
        id: &str,
        f: impl FnOnce(&mut Value) -> bool + Send,
        ev: impl FnOnce(&Value) -> Vec<Value> + Send,
    ) -> DbResult<Option<(Value, Vec<u64>)>> {
        if !safe(kind) || !safe(id) {
            return Err("unsafe identifier".into());
        }
        match self {
            Db::File(fdb) => {
                let mut st = fdb.state.lock().await;
                let key = (kind.to_string(), id.to_string());
                let Some((project, mut v)) = st.objects.get(&key).cloned() else {
                    return Ok(None);
                };
                if !f(&mut v) {
                    return Ok(None);
                }
                let before = st.objects.get(&key).cloned();
                let path = fdb.object_path(kind, id);
                write_atomic(
                    &path,
                    &serde_json::to_vec_pretty(&v).map_err(|e| e.to_string())?,
                )?;
                st.objects.insert(key.clone(), (project, v.clone()));
                let evs = ev(&v);
                let seqs = fdb.append_locked(&mut st, &v, evs).inspect_err(|_| {
                    fdb.restore(&mut st, &path, key, before);
                })?;
                Ok(Some((v, seqs)))
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                // The per-job lock of append_event first, then the row: one order everywhere.
                sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
                    .bind(id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                let row: Option<(String, String)> = sqlx::query_as(
                    "SELECT project, COALESCE(doc, body::text) FROM cl_objects WHERE kind = $1 AND id = $2 FOR UPDATE",
                )
                .bind(kind)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                let Some((project, text)) = row else {
                    return Ok(None);
                };
                let mut v = parse_doc(&text)?;
                if !f(&mut v) {
                    return Ok(None);
                }
                pg_put(&mut tx, kind, id, &project, &v).await?;
                let evs = ev(&v);
                let seqs = pg_append_events(&mut tx, &v, evs).await?;
                tx.commit().await.map_err(|e| e.to_string())?;
                Ok(Some((v, seqs)))
            }
        }
    }

    /// Claim up to `limit` undelivered outbox entries for `owner` for `lease_ms` (entries
    /// claimed by a dispatcher that stopped become claimable again when the lease ends).
    pub async fn outbox_claim(
        &self,
        owner: &str,
        limit: usize,
        lease_ms: u64,
    ) -> DbResult<Vec<OutboxEntry>> {
        let now = now_ms();
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let mut out = vec![];
                for e in st.outbox.iter_mut() {
                    if out.len() == limit {
                        break;
                    }
                    if e.delivered_at.is_none() && e.claim_until.is_none_or(|u| u < now) {
                        e.claimed_by = Some(owner.into());
                        e.claim_until = Some(now + lease_ms);
                        e.attempts += 1;
                        out.push(e.clone());
                    }
                }
                if !out.is_empty() {
                    f.persist_outbox(&st)?;
                }
                Ok(out)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let rows: Vec<OutboxRow> = sqlx::query_as(
                    "UPDATE cl_outbox SET claimed_by = $1, claim_until = $2, attempts = attempts + 1 WHERE id IN (SELECT id FROM cl_outbox WHERE delivered_at IS NULL AND (claim_until IS NULL OR claim_until < $3) ORDER BY id LIMIT $4 FOR UPDATE SKIP LOCKED) RETURNING id, dedup_key, topic, body, created_at, delivered_at, claimed_by, claim_until, attempts",
                )
                .bind(owner)
                .bind((now + lease_ms) as i64)
                .bind(now as i64)
                .bind(limit as i64)
                .fetch_all(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                let mut out: Vec<OutboxEntry> = rows.into_iter().map(outbox_row).collect();
                out.sort_by_key(|e| e.id);
                Ok(out)
            }
        }
    }

    /// Mark an entry delivered (only by the dispatcher that holds its claim).
    pub async fn outbox_ack(&self, id: u64, owner: &str) -> DbResult<bool> {
        let now = now_ms();
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let Some(e) = st.outbox.iter_mut().find(|e| e.id == id) else {
                    return Ok(false);
                };
                if e.delivered_at.is_some() || e.claimed_by.as_deref() != Some(owner) {
                    return Ok(false);
                }
                e.delivered_at = Some(now);
                f.persist_outbox(&st)?;
                Ok(true)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r = sqlx::query("UPDATE cl_outbox SET delivered_at = $3 WHERE id = $1 AND claimed_by = $2 AND delivered_at IS NULL")
                    .bind(id as i64)
                    .bind(owner)
                    .bind(now as i64)
                    .execute(&p.pool)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(r.rows_affected() == 1)
            }
        }
    }

    /// Every outbox entry, oldest first (inspection and tests).
    pub async fn outbox(&self) -> DbResult<Vec<OutboxEntry>> {
        match self {
            Db::File(f) => Ok(f.state.lock().await.outbox.clone()),
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let rows: Vec<OutboxRow> = sqlx::query_as(
                    "SELECT id, dedup_key, topic, body, created_at, delivered_at, claimed_by, claim_until, attempts FROM cl_outbox ORDER BY id",
                )
                .fetch_all(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                Ok(rows.into_iter().map(outbox_row).collect())
            }
        }
    }

    /// Delete one document; true if it existed.
    pub async fn delete(&self, kind: &str, id: &str) -> DbResult<bool> {
        if !safe(kind) || !safe(id) {
            return Err("unsafe identifier".into());
        }
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let had = st.objects.remove(&(kind.into(), id.into())).is_some();
                match std::fs::remove_file(f.object_path(kind, id)) {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.to_string()),
                }
                Ok(had)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r = sqlx::query("DELETE FROM cl_objects WHERE kind = $1 AND id = $2")
                    .bind(kind)
                    .bind(id)
                    .execute(&p.pool)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(r.rows_affected() == 1)
            }
        }
    }

    /// Delete a job's event log and its outbox entries.
    pub async fn delete_events(&self, job: &str) -> DbResult<()> {
        if !safe(job) {
            return Err("unsafe identifier".into());
        }
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                st.events.remove(job);
                let prefix = format!("job:{job}:");
                let before = st.outbox.len();
                st.outbox.retain(|e| !e.dedup_key.starts_with(&prefix));
                if st.outbox.len() != before {
                    f.persist_outbox(&st)?;
                }
                match std::fs::remove_file(f.root.join("events").join(format!("{job}.jsonl"))) {
                    Ok(()) => Ok(()),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(e) => Err(e.to_string()),
                }
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                sqlx::query("DELETE FROM cl_events WHERE job = $1")
                    .bind(job)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                sqlx::query("DELETE FROM cl_outbox WHERE dedup_key LIKE $1")
                    .bind(format!("job:{job}:%"))
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                tx.commit().await.map_err(|e| e.to_string())
            }
        }
    }

    /// Delete idempotency records that point at any of `refs` (objects that were deleted).
    pub async fn delete_idempotency_refs(&self, refs: &[String]) -> DbResult<usize> {
        if refs.is_empty() {
            return Ok(0);
        }
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let set: std::collections::BTreeSet<&String> = refs.iter().collect();
                let before = st.idem.len();
                st.idem.retain(|_, (_, r, _)| !set.contains(r));
                let n = before - st.idem.len();
                if n > 0 {
                    f.persist_idem(&st)?;
                }
                Ok(n)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r = sqlx::query("DELETE FROM cl_idempotency WHERE ref = ANY($1)")
                    .bind(refs)
                    .execute(&p.pool)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(r.rows_affected() as usize)
            }
        }
    }

    /// Idempotency records reserved before `cutoff_ms` are forgotten (far past any client
    /// retry window); returns how many.
    pub async fn expire_idempotency(&self, cutoff_ms: u64) -> DbResult<usize> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let before = st.idem.len();
                st.idem.retain(|_, (_, _, at)| *at >= cutoff_ms);
                let n = before - st.idem.len();
                if n > 0 {
                    f.persist_idem(&st)?;
                }
                Ok(n)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r = sqlx::query(
                    "DELETE FROM cl_idempotency WHERE created_at < to_timestamp($1::double precision / 1000)",
                )
                .bind(cutoff_ms as i64)
                .execute(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                Ok(r.rows_affected() as usize)
            }
        }
    }

    /// Webhook delivery and signature records received before `cutoff_ms` are forgotten.
    pub async fn expire_deliveries(&self, cutoff_ms: u64) -> DbResult<usize> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let before = st.deliveries.len();
                st.deliveries.retain(|_, at| *at >= cutoff_ms);
                let n = before - st.deliveries.len();
                if n > 0 {
                    f.persist_deliveries(&st)?;
                }
                Ok(n)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r = sqlx::query("DELETE FROM cl_deliveries WHERE received_at < $1")
                    .bind(cutoff_ms as i64)
                    .execute(&p.pool)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(r.rows_affected() as usize)
            }
        }
    }

    /// Drop delivered outbox entries older than `delivered_cutoff_ms` and undelivered ones
    /// older than `pending_cutoff_ms`; returns (delivered, undelivered) counts.
    pub async fn expire_outbox(
        &self,
        delivered_cutoff_ms: u64,
        pending_cutoff_ms: u64,
    ) -> DbResult<(usize, usize)> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let (mut d, mut u) = (0, 0);
                st.outbox.retain(|e| match e.delivered_at {
                    Some(at) if at < delivered_cutoff_ms => {
                        d += 1;
                        false
                    }
                    None if e.created_at < pending_cutoff_ms => {
                        u += 1;
                        false
                    }
                    _ => true,
                });
                if d + u > 0 {
                    f.persist_outbox(&st)?;
                }
                Ok((d, u))
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let d = sqlx::query(
                    "DELETE FROM cl_outbox WHERE delivered_at IS NOT NULL AND delivered_at < $1",
                )
                .bind(delivered_cutoff_ms as i64)
                .execute(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                let u = sqlx::query(
                    "DELETE FROM cl_outbox WHERE delivered_at IS NULL AND created_at < $1",
                )
                .bind(pending_cutoff_ms as i64)
                .execute(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                Ok((d.rows_affected() as usize, u.rows_affected() as usize))
            }
        }
    }

    /// Delete the event logs of jobs that no longer exist, once their last event is older
    /// than `cutoff_ms`.
    pub async fn delete_orphan_events(&self, cutoff_ms: u64) -> DbResult<usize> {
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let orphans: Vec<String> = st
                    .events
                    .iter()
                    .filter(|(job, evs)| {
                        !st.objects
                            .contains_key(&("job".to_string(), (*job).clone()))
                            && evs
                                .last()
                                .and_then(|e| e["at"].as_u64())
                                .is_some_and(|at| at < cutoff_ms)
                    })
                    .map(|(j, _)| j.clone())
                    .collect();
                for j in &orphans {
                    st.events.remove(j);
                    let _ = std::fs::remove_file(f.root.join("events").join(format!("{j}.jsonl")));
                }
                Ok(orphans.len())
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r = sqlx::query(
                    "DELETE FROM cl_events e WHERE NOT EXISTS (SELECT 1 FROM cl_objects o WHERE o.kind = 'job' AND o.id = e.job) AND NOT EXISTS (SELECT 1 FROM cl_events n WHERE n.job = e.job AND NOT (CASE WHEN n.body->>'at' ~ '^[0-9]{1,18}$' THEN (n.body->>'at')::bigint < $1 ELSE false END))",
                )
                .bind(cutoff_ms as i64)
                .execute(&p.pool)
                .await
                .map_err(|e| e.to_string())?;
                Ok(r.rows_affected() as usize)
            }
        }
    }

    /// The directory of the file store (None for PostgreSQL).
    pub fn file_root(&self) -> Option<PathBuf> {
        match self {
            Db::File(f) => Some(f.root.clone()),
            #[cfg(feature = "postgres")]
            Db::Pg(_) => None,
        }
    }

    /// Every document kind present.
    pub async fn kinds(&self) -> DbResult<Vec<String>> {
        match self {
            Db::File(f) => {
                let st = f.state.lock().await;
                let mut ks: Vec<String> = st.objects.keys().map(|(k, _)| k.clone()).collect();
                ks.dedup();
                Ok(ks)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let rows: Vec<(String,)> =
                    sqlx::query_as("SELECT DISTINCT kind FROM cl_objects ORDER BY kind")
                        .fetch_all(&p.pool)
                        .await
                        .map_err(|e| e.to_string())?;
                Ok(rows.into_iter().map(|r| r.0).collect())
            }
        }
    }

    /// Every CAS digest referenced by a live document. Audit records name digests but do not
    /// hold them. See [`crate::cas::refs_in`] for what counts as a reference.
    pub async fn live_cas_refs(&self) -> DbResult<std::collections::BTreeSet<String>> {
        let mut out = std::collections::BTreeSet::new();
        for kind in self.kinds().await? {
            if kind == "audit" {
                continue;
            }
            let mut after: Option<String> = None;
            loop {
                let page = self.list(&kind, None, after.as_deref(), 500).await?;
                for v in &page {
                    crate::cas::refs_in(v, &mut out);
                }
                match page.last().and_then(|v| v["id"].as_str()) {
                    Some(id) if page.len() == 500 => after = Some(id.to_string()),
                    _ => break,
                }
            }
        }
        Ok(out)
    }

    /// Record that `digest` is being written now. Called before the object is written; a
    /// collector holding this digest makes the call wait until it is done.
    pub async fn cas_pin(&self, digest: &str, size: u64, now: u64) -> DbResult<()> {
        match self {
            Db::File(f) => {
                f.state.lock().await.pins.insert(digest.to_string(), now);
                Ok(())
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                sqlx::query("INSERT INTO cl_cas (digest, size, touched_at) VALUES ($1, $2, $3) ON CONFLICT (digest) DO UPDATE SET touched_at = GREATEST(cl_cas.touched_at, EXCLUDED.touched_at), size = EXCLUDED.size")
                    .bind(digest)
                    .bind(size as i64)
                    .bind(now as i64)
                    .execute(&p.pool)
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(())
            }
        }
    }

    /// Pinned digests with their last write.
    pub async fn cas_pins(&self) -> DbResult<Vec<(String, u64)>> {
        match self {
            Db::File(f) => Ok(f
                .state
                .lock()
                .await
                .pins
                .iter()
                .map(|(d, t)| (d.clone(), *t))
                .collect()),
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let rows: Vec<(String, i64)> =
                    sqlx::query_as("SELECT digest, touched_at FROM cl_cas ORDER BY digest")
                        .fetch_all(&p.pool)
                        .await
                        .map_err(|e| e.to_string())?;
                Ok(rows.into_iter().map(|(d, t)| (d, t as u64)).collect())
            }
        }
    }

    /// Lock `digest` for collection if it was last written before `cutoff_ms` (an object
    /// without a pin counts from `stored_at_ms`, its time in the store). None: written
    /// recently, keep it. The caller deletes the object, then commits the returned lock.
    pub async fn cas_reap_begin(
        &self,
        digest: &str,
        cutoff_ms: u64,
        stored_at_ms: u64,
    ) -> DbResult<Option<CasReap>> {
        match self {
            Db::File(f) => {
                let st = f.state.lock().await;
                let touched = st.pins.get(digest).copied().unwrap_or(stored_at_ms);
                Ok((touched < cutoff_ms).then(|| CasReap::File(digest.to_string())))
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut tx = p.pool.begin().await.map_err(|e| e.to_string())?;
                sqlx::query("INSERT INTO cl_cas (digest, size, touched_at) VALUES ($1, 0, $2) ON CONFLICT (digest) DO NOTHING")
                    .bind(digest)
                    .bind(stored_at_ms as i64)
                    .execute(&mut *tx)
                    .await
                    .map_err(|e| e.to_string())?;
                let (touched,): (i64,) =
                    sqlx::query_as("SELECT touched_at FROM cl_cas WHERE digest = $1 FOR UPDATE")
                        .bind(digest)
                        .fetch_one(&mut *tx)
                        .await
                        .map_err(|e| e.to_string())?;
                if touched as u64 >= cutoff_ms {
                    return Ok(None);
                }
                Ok(Some(CasReap::Pg(tx, digest.to_string())))
            }
        }
    }

    /// Forget pins of digests the store does not hold that were last written before
    /// `cutoff_ms` (writes that failed after pinning).
    pub async fn cas_unpin_stale(&self, digests: &[String], cutoff_ms: u64) -> DbResult<usize> {
        if digests.is_empty() {
            return Ok(0);
        }
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let mut n = 0;
                for d in digests {
                    if st.pins.get(d).is_some_and(|t| *t < cutoff_ms) {
                        st.pins.remove(d);
                        n += 1;
                    }
                }
                Ok(n)
            }
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let r =
                    sqlx::query("DELETE FROM cl_cas WHERE digest = ANY($1) AND touched_at < $2")
                        .bind(digests)
                        .bind(cutoff_ms as i64)
                        .execute(&p.pool)
                        .await
                        .map_err(|e| e.to_string())?;
                Ok(r.rows_affected() as usize)
            }
        }
    }

    /// Take the maintenance lock if no other process holds it (one retention and reaper
    /// run at a time per metadata store).
    pub async fn try_maintenance_lock(&self) -> DbResult<Option<MaintenanceLock>> {
        match self {
            Db::File(_) => Ok(Some(MaintenanceLock::File)),
            #[cfg(feature = "postgres")]
            Db::Pg(p) => {
                let mut c = p.pool.acquire().await.map_err(|e| e.to_string())?.detach();
                let (ok,): (bool,) =
                    sqlx::query_as("SELECT pg_try_advisory_lock(hashtext(current_schema() || '.contractlens.maintenance'))")
                        .fetch_one(&mut c)
                        .await
                        .map_err(|e| e.to_string())?;
                Ok(ok.then_some(MaintenanceLock::Pg(c)))
            }
        }
    }
}

impl MaintenanceLock {
    /// Release explicitly (dropping the lock closes its connection, which releases it too).
    pub async fn release(self) {
        #[cfg(feature = "postgres")]
        if let MaintenanceLock::Pg(mut c) = self {
            let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext(current_schema() || '.contractlens.maintenance'))")
                .execute(&mut c)
                .await;
            use sqlx::Connection;
            let _ = c.close().await;
        }
    }
}
