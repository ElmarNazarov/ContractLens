//! Durable metadata store. Documents are typed JSON objects keyed by (kind, id) and scoped by
//! project. Two backends: a local file store (personal mode) and PostgreSQL (team mode).
//! Job leases, ordered per-job events, idempotency records, webhook deliveries and the
//! append-only audit log live here as well.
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
}

#[derive(Default)]
struct FileState {
    objects: BTreeMap<(String, String), (String, Value)>,
    events: BTreeMap<String, Vec<Value>>,
    /// scope -> (request hash, reserved object id, reserved at in ms).
    idem: BTreeMap<String, (String, String, u64)>,
    deliveries: BTreeMap<String, u64>,
}

fn write_atomic(p: &Path, bytes: &[u8]) -> DbResult<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, p).map_err(|e| e.to_string())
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
        Ok(FileDb {
            root: root.to_path_buf(),
            state: Mutex::new(st),
        })
    }
}

#[cfg(feature = "postgres")]
#[derive(Clone)]
pub struct PgDb {
    pool: sqlx::PgPool,
}

#[cfg(feature = "postgres")]
const MIGRATIONS: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS cl_schema_version (version INT PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT now())",
    "CREATE TABLE IF NOT EXISTS cl_objects (kind TEXT NOT NULL, id TEXT NOT NULL, project TEXT NOT NULL, body JSONB NOT NULL, updated_at TIMESTAMPTZ NOT NULL DEFAULT now(), PRIMARY KEY (kind, id))",
    "CREATE INDEX IF NOT EXISTS cl_objects_project ON cl_objects (kind, project, id)",
    "CREATE TABLE IF NOT EXISTS cl_events (job TEXT NOT NULL, seq BIGINT NOT NULL, body JSONB NOT NULL, PRIMARY KEY (job, seq))",
    "CREATE TABLE IF NOT EXISTS cl_idempotency (scope TEXT PRIMARY KEY, hash TEXT NOT NULL, ref TEXT NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT now())",
    "CREATE TABLE IF NOT EXISTS cl_deliveries (id TEXT PRIMARY KEY, received_at BIGINT NOT NULL)",
    "INSERT INTO cl_schema_version (version) VALUES (1) ON CONFLICT DO NOTHING",
    // v2: the exact JSON text of every document. JSONB rewrites number spelling (`5.0E-1`
    // becomes `0.50`) and rejects NUL, which would break digests computed over that text;
    // `body` stays as a query copy, `doc` is authoritative.
    "ALTER TABLE cl_objects ADD COLUMN IF NOT EXISTS doc TEXT",
    "INSERT INTO cl_schema_version (version) VALUES (2) ON CONFLICT DO NOTHING",
];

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

#[cfg(feature = "postgres")]
impl PgDb {
    pub async fn connect(url: &str) -> DbResult<PgDb> {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .max_connections(10)
            .connect(url)
            .await
            .map_err(|e| format!("postgres: {e}"))?;
        for m in MIGRATIONS {
            sqlx::query(*m)
                .execute(&pool)
                .await
                .map_err(|e| format!("migration failed: {e}"))?;
        }
        Ok(PgDb { pool })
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

    /// Atomically claim the oldest queued job (or one whose lease expired).
    pub async fn claim_job(&self, worker: &str, lease_ms: u64) -> DbResult<Option<Value>> {
        let now = now_ms();
        let lease = serde_json::json!({"owner": worker, "expiresAt": now + lease_ms});
        match self {
            Db::File(f) => {
                let mut st = f.state.lock().await;
                let hit = st
                    .objects
                    .iter()
                    .filter(|((k, _), _)| k == "job")
                    .find(|(_, (_, v))| {
                        v["state"] == "queued"
                            || (v["state"] == "running"
                                && v["lease"]["expiresAt"].as_u64().is_some_and(|e| e < now))
                    })
                    .map(|(k, (p, v))| (k.clone(), p.clone(), v.clone()));
                let Some((key, project, mut v)) = hit else {
                    return Ok(None);
                };
                v["state"] = "running".into();
                v["lease"] = lease;
                v["attempts"] = (v["attempts"].as_u64().unwrap_or(0) + 1).into();
                if v["startedAt"].is_null() {
                    v["startedAt"] = now.into();
                }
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
                let row: Option<(String, String, String)> = sqlx::query_as(
                    "SELECT id, project, COALESCE(doc, body::text) FROM cl_objects WHERE kind = 'job' AND (body->>'state' = 'queued' OR (body->>'state' = 'running' AND (body->'lease'->>'expiresAt')::bigint < $1)) ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED",
                )
                .bind(now as i64)
                .fetch_optional(&mut *tx)
                .await
                .map_err(|e| e.to_string())?;
                let Some((id, project, text)) = row else {
                    return Ok(None);
                };
                let mut v = parse_doc(&text)?;
                v["state"] = "running".into();
                v["lease"] = lease;
                v["attempts"] = (v["attempts"].as_u64().unwrap_or(0) + 1).into();
                if v["startedAt"].is_null() {
                    v["startedAt"] = now.into();
                }
                pg_put(&mut tx, "job", &id, &project, &v).await?;
                tx.commit().await.map_err(|e| e.to_string())?;
                Ok(Some(v))
            }
        }
    }
}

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
        other => other,
    }
}
