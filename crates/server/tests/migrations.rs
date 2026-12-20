//! PostgreSQL migrations and transactional outbox (CL-FR-38, CL-NFR-16). Each test uses a
//! fresh schema of `CONTRACTLENS_TEST_DATABASE_URL` and is skipped without it.
#![cfg(feature = "postgres")]
mod common;

use common::*;
use contractlens_server::db::{Db, PgDb};
use contractlens_server::migrate;
use serde_json::json;

async fn url() -> Option<String> {
    let Some(base) = pg_url() else {
        eprintln!("skipped: CONTRACTLENS_TEST_DATABASE_URL not set");
        return None;
    };
    Some(fresh_schema_url(&base).await)
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_startups_on_an_empty_database_migrate_once() {
    let Some(u) = url().await else { return };
    let mut tasks = vec![];
    for _ in 0..4 {
        let u = u.clone();
        tasks.push(tokio::spawn(async move {
            PgDb::connect(&u, None).await.map(|_| ())
        }));
    }
    for t in tasks {
        t.await.unwrap().expect("every replica starts");
    }
    let pool = PgDb::pool_only(&u, None).await.unwrap();
    let r = migrate::check(&pool).await.unwrap();
    assert_eq!(
        (r.from, r.supported),
        (migrate::SCHEMA_VERSION, migrate::SCHEMA_VERSION)
    );
    let (n,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM cl_schema_version")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, migrate::SCHEMA_VERSION as i64);
    // Migrating again changes nothing.
    assert!(migrate::migrate(&pool).await.unwrap().applied.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_newer_than_the_binary_is_refused() {
    let Some(u) = url().await else { return };
    PgDb::connect(&u, None).await.unwrap();
    let pool = PgDb::pool_only(&u, None).await.unwrap();
    sqlx::query("INSERT INTO cl_schema_version (version) VALUES (99)")
        .execute(&pool)
        .await
        .unwrap();
    let e = PgDb::connect(&u, None).await.err().expect("refused");
    assert!(e.contains("99") && e.contains("newer"), "{e}");
    let e = migrate::check(&pool).await.unwrap_err();
    assert!(e.contains("newer"), "{e}");
    // The server refuses to start, too.
    let cfg: contractlens_server::state::Config =
        serde_json::from_value(json!({"dataDir": tmp("pg99").to_string_lossy(), "databaseUrl": u}))
            .unwrap();
    assert!(
        contractlens_server::state::AppState::new(cfg)
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn version_1_rows_without_exact_text_read_back() {
    let Some(u) = url().await else { return };
    let pool = PgDb::pool_only(&u, None).await.unwrap();
    // The schema exactly as the first release created it, with one document.
    for s in [
        "CREATE TABLE cl_schema_version (version INT PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT now())",
        "CREATE TABLE cl_objects (kind TEXT NOT NULL, id TEXT NOT NULL, project TEXT NOT NULL, body JSONB NOT NULL, updated_at TIMESTAMPTZ NOT NULL DEFAULT now(), PRIMARY KEY (kind, id))",
        "CREATE INDEX cl_objects_project ON cl_objects (kind, project, id)",
        "CREATE TABLE cl_events (job TEXT NOT NULL, seq BIGINT NOT NULL, body JSONB NOT NULL, PRIMARY KEY (job, seq))",
        "CREATE TABLE cl_idempotency (scope TEXT PRIMARY KEY, hash TEXT NOT NULL, ref TEXT NOT NULL, created_at TIMESTAMPTZ NOT NULL DEFAULT now())",
        "CREATE TABLE cl_deliveries (id TEXT PRIMARY KEY, received_at BIGINT NOT NULL)",
        "INSERT INTO cl_schema_version (version) VALUES (1)",
        r#"INSERT INTO cl_objects (kind, id, project, body) VALUES ('project', 'prj_00000000000000000000v1', 'prj_00000000000000000000v1', '{"id":"prj_00000000000000000000v1","name":"old","members":{}}')"#,
    ] {
        sqlx::query(s).execute(&pool).await.unwrap();
    }
    let r = migrate::check(&pool).await.unwrap();
    assert_eq!(r.from, 1);
    let db = Db::Pg(PgDb::connect(&u, None).await.unwrap());
    let doc = db
        .get("project", "prj_00000000000000000000v1")
        .await
        .unwrap()
        .expect("the version 1 row");
    assert_eq!(doc["name"], "old");
    let all = db.list("project", None, None, 10).await.unwrap();
    assert_eq!(all.len(), 1);
    let (doc_text,): (Option<String>,) =
        sqlx::query_as("SELECT doc FROM cl_objects WHERE id = 'prj_00000000000000000000v1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(doc_text.is_none(), "reading does not rewrite the row");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_event_write_rolls_back_the_state_change() {
    let Some(u) = url().await else { return };
    let db = Db::Pg(PgDb::connect(&u, None).await.unwrap());
    let jid = contractlens_server::db::new_id("job");
    let doc = json!({"id": jid, "projectId": "prj_x", "kind": "verification", "state": "queued"});
    db.put_with_events("job", &jid, "prj_x", &doc, vec![json!({"type": "queued"})])
        .await
        .unwrap();
    // JSONB refuses NUL, so this event cannot be stored: neither may the state change.
    let r = db
        .update_with_events(
            "job",
            &jid,
            |j| {
                j["state"] = json!("running");
                true
            },
            |_| vec![json!({"type": "started", "note": "a\u{0}b"})],
        )
        .await;
    assert!(r.is_err(), "{r:?}");
    let j = db.get("job", &jid).await.unwrap().unwrap();
    assert_eq!(j["state"], "queued");
    assert_eq!(db.events(&jid, 0).await.unwrap().len(), 1);
    assert_eq!(db.outbox().await.unwrap().len(), 1);
}
