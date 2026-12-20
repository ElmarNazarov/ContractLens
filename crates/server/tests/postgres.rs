//! PostgreSQL runtime behaviour (CL-FR-38, CL-NFR-15, CL-NFR-16): migrations under an advisory
//! lock with concurrent starts, the v1 -> v2 upgrade, refusal of a newer schema, atomic job
//! admission, fair capped claiming and atomic quota accounting across connections.
//! Each test uses its own throwaway database on the server named by
//! CONTRACTLENS_TEST_DATABASE_URL; without it the tests are skipped.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use contractlens_server::{api, db, migrate, quota, state};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

/// A fresh database on the test server; returns its URL (None: no test server configured).
async fn fresh_db() -> Option<String> {
    let Ok(url) = std::env::var("CONTRACTLENS_TEST_DATABASE_URL") else {
        eprintln!("skipped: CONTRACTLENS_TEST_DATABASE_URL not set");
        return None;
    };
    let (base, query) = match url.split_once('?') {
        Some((b, q)) => (b.to_string(), format!("?{q}")),
        None => (url.clone(), String::new()),
    };
    let (server, _) = base.rsplit_once('/').unwrap();
    let name = format!("cl_test_{}", uuid::Uuid::new_v4().simple());
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&pool)
        .await
        .unwrap();
    pool.close().await;
    Some(format!("{server}/{name}{query}"))
}

/// The v1 schema exactly as the first release created it (frozen here on purpose).
const V1: &[&str] = &[
    "CREATE TABLE IF NOT EXISTS cl_schema_version (version INT PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT now())",
    "CREATE TABLE IF NOT EXISTS cl_objects (kind TEXT NOT NULL, id TEXT NOT NULL, project TEXT NOT NULL, body JSONB NOT NULL, updated_at TIMESTAMPTZ NOT NULL DEFAULT now(), PRIMARY KEY (kind, id))",
    "CREATE INDEX IF NOT EXISTS cl_objects_project ON cl_objects (kind, project, id)",
    "CREATE TABLE IF NOT EXISTS cl_events (job TEXT NOT NULL, seq BIGINT NOT NULL, body JSONB NOT NULL, PRIMARY KEY (job, seq))",
    "CREATE TABLE IF NOT EXISTS cl_idempotency (scope TEXT PRIMARY KEY, hash TEXT NOT NULL, ref TEXT NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT now())",
    "CREATE TABLE IF NOT EXISTS cl_deliveries (id TEXT PRIMARY KEY, received_at BIGINT NOT NULL)",
    "INSERT INTO cl_schema_version (version) VALUES (1) ON CONFLICT DO NOTHING",
];

#[tokio::test(flavor = "multi_thread")]
async fn v1_databases_upgrade_once_even_when_replicas_start_together() {
    let Some(url) = fresh_db().await else { return };
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    for s in V1 {
        sqlx::query(*s).execute(&pool).await.unwrap();
    }
    // A document written by a v1 server (JSONB body only).
    let old = json!({"id": "prj_00000000000000000001", "name": "from v1", "createdBy": "admin", "members": {"admin": "Owner"}});
    sqlx::query("INSERT INTO cl_objects (kind, id, project, body) VALUES ('project', $1, $1, $2)")
        .bind("prj_00000000000000000001")
        .bind(sqlx::types::Json(old.clone()))
        .execute(&pool)
        .await
        .unwrap();
    // Four replicas start at once: the advisory lock serializes the migration.
    let mut starts = vec![];
    for _ in 0..4 {
        let url = url.clone();
        starts.push(tokio::spawn(async move {
            db::PgDb::connect(&url, None).await.map(|_| ())
        }));
    }
    for s in starts {
        s.await.unwrap().expect("concurrent start");
    }
    let (v,): (i32,) = sqlx::query_as("SELECT MAX(version) FROM cl_schema_version")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(v, migrate::SCHEMA_VERSION);
    assert!(v >= 2);
    let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM cl_schema_version")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows as i32, v, "one row per version, no duplicates");
    let (idx,): (bool,) =
        sqlx::query_as("SELECT to_regclass('cl_objects_active_jobs') IS NOT NULL")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(idx);
    // The v1 document is still readable through the upgraded store.
    let d = tempdir("pg-up");
    let st = app_state(&url, &d, json!({})).await;
    let back = st
        .db
        .get("project", "prj_00000000000000000001")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(back["name"], "from v1");
    pool.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_schema_newer_than_the_binary_is_refused() {
    let Some(url) = fresh_db().await else { return };
    db::PgDb::connect(&url, None).await.unwrap();
    let pool = sqlx::PgPool::connect(&url).await.unwrap();
    sqlx::query("INSERT INTO cl_schema_version (version) VALUES ($1)")
        .bind(migrate::SCHEMA_VERSION + 1)
        .execute(&pool)
        .await
        .unwrap();
    let err = db::PgDb::connect(&url, None).await.err().expect("refused");
    assert!(err.contains("newer than this server"), "{err}");
    // The refusal changed nothing.
    let (v,): (i32,) = sqlx::query_as("SELECT MAX(version) FROM cl_schema_version")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(v, migrate::SCHEMA_VERSION + 1);
    pool.close().await;
}

fn tempdir(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("cl-pg-{name}-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

async fn app_state(url: &str, dir: &std::path::Path, extra: Value) -> state::St {
    let mut cfg = json!({"dataDir": dir.to_string_lossy(), "databaseUrl": url});
    for (k, v) in extra.as_object().unwrap() {
        cfg[k] = v.clone();
    }
    Arc::new(
        state::AppState::new(serde_json::from_value(cfg).unwrap())
            .await
            .unwrap(),
    )
}

const ORDER: &str = r#"{"title":"Order","type":"object","required":["id","status"],"properties":{"id":{"type":"string","maxLength":20},"status":{"type":"string","enum":["new","paid","void"]}}}"#;
const INVOICE: &str = r#"{"title":"Invoice","type":"object","required":["ref","state"],"properties":{"ref":{"type":"string","maxLength":20},"state":{"type":"string","enum":["open","done"]}}}"#;
const LOSSY: &str = "apiVersion: contractlens.io/v1\nname: order-invoice\nsource: erp#Order\ntarget: acc#Invoice\nmode: preserve_selected\npreserve: [id, status]\nmapping:\n  ref: {op: field, path: id}\n  state: {op: map_enum, value: {op: field, path: status}, cases: {new: open, paid: done, void: done}}\n";

async fn call(
    app: &axum::Router,
    method: &str,
    uri: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut b = Request::builder().method(method).uri(uri);
    let body = match body {
        Some(v) => {
            b = b.header("content-type", "application/json");
            Body::from(v.to_string())
        }
        None => Body::empty(),
    };
    let r = app.clone().oneshot(b.body(body).unwrap()).await.unwrap();
    let s = r.status();
    let bytes = http_body_util::BodyExt::collect(r.into_body())
        .await
        .unwrap()
        .to_bytes();
    (s, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

#[tokio::test(flavor = "multi_thread")]
async fn admission_claims_and_quotas_are_atomic_across_connections() {
    let Some(url) = fresh_db().await else { return };
    let d = tempdir("pg-atomic");
    let st = app_state(
        &url,
        &d,
        json!({"maxQueuedJobsPerProject": 5, "quotas": {"maxStorageBytesPerProject": 1000000}}),
    )
    .await;
    assert_eq!(st.db.backend(), "postgres");
    let app =
        api::router(st.clone()).layer(axum::middleware::from_fn(contractlens_server::middleware));
    let (_, p) = call(&app, "POST", "/v1/projects", Some(json!({"name": "pg"}))).await;
    let pid = p["id"].as_str().unwrap().to_string();
    for (name, text) in [("erp", ORDER), ("acc", INVOICE)] {
        let (s, v) = call(
            &app,
            "POST",
            &format!("/v1/projects/{pid}/schemas"),
            Some(json!({"name": name, "format": "jsonschema", "text": text})),
        )
        .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
    }
    let (_, m) = call(
        &app,
        "POST",
        &format!("/v1/projects/{pid}/mappings"),
        Some(json!({"text": LOSSY})),
    )
    .await;
    let (_, ver) = call(
        &app,
        "POST",
        &format!(
            "/v1/mappings/{}/approve",
            m["mapping"]["id"].as_str().unwrap()
        ),
        Some(json!({"revisionId": m["revision"]["id"]})),
    )
    .await;
    let uri = format!(
        "/v1/mapping-versions/{}/verification-jobs",
        ver["id"].as_str().unwrap()
    );
    // 20 concurrent submissions against a limit of 5.
    let mut tasks = vec![];
    for _ in 0..20 {
        let app = app.clone();
        let uri = uri.clone();
        tasks.push(tokio::spawn(async move {
            call(&app, "POST", &uri, None).await.0
        }));
    }
    let mut codes = vec![];
    for t in tasks {
        codes.push(t.await.unwrap());
    }
    assert_eq!(
        codes.iter().filter(|c| **c == StatusCode::ACCEPTED).count(),
        5,
        "{codes:?}"
    );
    assert_eq!(
        codes
            .iter()
            .filter(|c| **c == StatusCode::TOO_MANY_REQUESTS)
            .count(),
        15,
        "{codes:?}"
    );

    // Concurrent claims honour the per-project running cap (2) and never double-claim.
    let mut claims = vec![];
    for i in 0..8 {
        let st = st.clone();
        claims.push(tokio::spawn(async move {
            st.db
                .claim_job_capped(&format!("w{i}"), 60_000, 2)
                .await
                .unwrap()
        }));
    }
    let mut got = vec![];
    for c in claims {
        if let Some(j) = c.await.unwrap() {
            got.push(j["id"].as_str().unwrap().to_string());
        }
    }
    got.sort();
    got.dedup();
    assert_eq!(got.len(), 2, "{got:?}");
    // Fairness: a second project's single job is claimed before project 1's backlog.
    let other = db::new_id("job");
    let doc = json!({"id": other, "projectId": "prj_other", "kind": "verification", "state": "queued", "input": {},
                     "attempts": 0, "cancelRequested": false, "result": null, "error": null, "createdAt": db::now_ms()});
    st.db.put("job", &other, "prj_other", &doc).await.unwrap();
    let next = st
        .db
        .claim_job_capped("w9", 60_000, 10)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next["id"], json!(other), "the idle project goes first");
    // A per-project override raises the cap for that project only.
    st.db
        .upsert("project_quota", &quota::quota_id(&pid), &pid, |q| {
            q["limits"] = json!({"maxRunningJobs": 3});
            true
        })
        .await
        .unwrap();
    let third = st
        .db
        .claim_job_capped("w10", 60_000, 2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(third["projectId"], json!(pid));
    assert!(
        st.db
            .claim_job_capped("w11", 60_000, 2)
            .await
            .unwrap()
            .is_none()
    );
    let counts = st.db.job_counts().await.unwrap();
    assert_eq!(
        counts.get(&("verification".into(), "running".into())),
        Some(&4)
    );

    // Storage reservations: 20 concurrent reservations of 100 bytes under a 1000-byte limit.
    st.db
        .upsert("project_quota", &quota::quota_id(&pid), &pid, |q| {
            q["limits"]["maxStorageBytes"] = json!(1000);
            q["usage"]["storageBytes"] = json!(0);
            true
        })
        .await
        .unwrap();
    let mut res = vec![];
    for _ in 0..20 {
        let st = st.clone();
        let pid = pid.clone();
        res.push(tokio::spawn(async move {
            quota::reserve_storage(&st, &pid, 100).await.is_ok()
        }));
    }
    let mut ok = 0;
    for r in res {
        ok += usize::from(r.await.unwrap());
    }
    assert_eq!(ok, 10);
    let q = st
        .db
        .get("project_quota", &quota::quota_id(&pid))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(q["usage"]["storageBytes"], 1000, "{q}");
}
