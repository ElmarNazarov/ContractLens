//! Storage lifecycle tests: content-addressed store writes and reads, the orphan reaper and
//! its race against concurrent writes, housekeeping expiry, and process roles of the file
//! store (CL-FR-38, CL-NFR-16).
mod common;

use common::*;
use contractlens_server::db::now_ms;
use contractlens_server::{retention, state};
use serde_json::json;

fn cas_dir(t: &T) -> std::path::PathBuf {
    t.st.cas.dir().expect("filesystem CAS").to_path_buf()
}

fn tmp_files(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".tmp"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_writes_of_one_object_never_expose_a_partial_file() {
    let t = app_idle("casrace", json!({})).await;
    let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    let digest = contractlens_core::digest::sha256(&bytes);
    let mut tasks = vec![];
    for i in 0..64 {
        let st = t.st.clone();
        let b = bytes.clone();
        let d = digest.clone();
        tasks.push(tokio::spawn(async move {
            if i % 2 == 0 {
                assert_eq!(st.cas_put(&b).await.unwrap(), d);
            } else {
                // A read sees the whole object or none of it, never a torn one.
                match st.cas_get(&d).await {
                    Ok(got) => assert_eq!(got.len(), b.len()),
                    Err(p) => assert_eq!(p.code, "NOT_FOUND", "{}", p.message),
                }
            }
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(t.st.cas_get(&digest).await.unwrap(), bytes);
    assert!(
        tmp_files(&cas_dir(&t)).is_empty(),
        "{:?}",
        tmp_files(&cas_dir(&t))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_corrupted_object_is_an_error_on_read_and_repaired_on_write() {
    let t = app_idle("casrepair", json!({})).await;
    let d = t.st.cas_put(b"evidence").await.unwrap();
    let path = cas_dir(&t).join(&d[7..]);
    std::fs::write(&path, b"evidencX").unwrap();
    let e = t.st.cas_get(&d).await.unwrap_err();
    assert_eq!(e.code, "INTERNAL_ERROR");
    assert_eq!(e.status, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    // Writing the same content again replaces the corrupted object.
    t.st.cas_put(b"evidence").await.unwrap();
    assert_eq!(t.st.cas_get(&d).await.unwrap(), b"evidence");
    // Malformed digests never touch the filesystem.
    assert_eq!(
        t.st.cas_get("sha256:../../etc/passwd")
            .await
            .unwrap_err()
            .code,
        "NOT_FOUND"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn split_roles_need_postgres_and_one_process_owns_a_file_store() {
    let d = tmp("roles");
    for role in ["api", "worker"] {
        let cfg: state::Config =
            serde_json::from_value(json!({"dataDir": d.to_string_lossy(), "role": role})).unwrap();
        let e = state::AppState::new(cfg).await.err().expect("refused");
        assert!(e.contains("PostgreSQL"), "{e}");
    }
    let cfg: state::Config =
        serde_json::from_value(json!({"dataDir": d.to_string_lossy(), "role": "both"})).unwrap();
    assert!(
        state::AppState::new(cfg)
            .await
            .err()
            .unwrap()
            .contains("unknown role")
    );
    // A second process (here: a second state) over the same file store is refused.
    if pg_suite() {
        return;
    }
    let cfg = || -> state::Config {
        serde_json::from_value(json!({"dataDir": d.to_string_lossy()})).unwrap()
    };
    let first = state::AppState::new(cfg()).await.unwrap();
    let e = state::AppState::new(cfg())
        .await
        .err()
        .expect("second open refused");
    assert!(e.contains("another process"), "{e}");
    drop(first);
    state::AppState::new(cfg())
        .await
        .expect("reopened after the first closed");
}

/// Seed one old and one fresh idempotency record and webhook delivery record.
async fn seed_housekeeping(d: &std::path::Path) {
    let now = now_ms();
    let day = retention::DAY_MS;
    if pg_suite() {
        return;
    }
    std::fs::create_dir_all(d.join("meta")).unwrap();
    std::fs::write(
        d.join("meta/idempotency.json"),
        json!({"old": ["h", "prj_old", now - 8 * day], "fresh": ["h", "prj_fresh", now]})
            .to_string(),
    )
    .unwrap();
    std::fs::write(
        d.join("meta/deliveries.json"),
        json!({"github:old": now - 91 * day, "github:fresh": now}).to_string(),
    )
    .unwrap();
}

#[cfg(feature = "postgres")]
async fn seed_housekeeping_pg(t: &T) {
    if let contractlens_server::db::Db::Pg(p) = &t.st.db {
        let now = now_ms() as i64;
        let day = retention::DAY_MS as i64;
        for (scope, age) in [("old", "8 days"), ("fresh", "0 seconds")] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO cl_idempotency (scope, hash, ref, created_at) VALUES ('{scope}', 'h', 'prj_{scope}', now() - interval '{age}')"
            )))
            .execute(p.pool())
            .await
            .unwrap();
        }
        for (id, at) in [("github:old", now - 91 * day), ("github:fresh", now)] {
            sqlx::query("INSERT INTO cl_deliveries (id, received_at) VALUES ($1, $2)")
                .bind(id)
                .bind(at)
                .execute(p.pool())
                .await
                .unwrap();
        }
    }
}

#[cfg(not(feature = "postgres"))]
async fn seed_housekeeping_pg(_t: &T) {}

#[tokio::test(flavor = "multi_thread")]
async fn the_reaper_collects_orphans_and_expired_records_and_keeps_what_is_referenced() {
    let d = tmp("reaper");
    seed_housekeeping(&d).await;
    let t = app_idle_in(d, json!({})).await;
    seed_housekeeping_pg(&t).await;
    let (pid, _) = setup(&t).await;
    let schemas = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let rid = schemas["items"][0]["latestRevisionId"].as_str().unwrap();
    let rev = t
        .ok("GET", &format!("/v1/schema-revisions/{rid}"), None)
        .await;
    let referenced = rev["textRef"].as_str().unwrap().to_string();
    // An object written by a request that failed before storing its document, and a
    // temporary file left by an interrupted write.
    let orphan =
        t.st.cas_put(b"left behind by a failed request")
            .await
            .unwrap();
    let stray = cas_dir(&t).join(format!(".{}.dead.tmp", &orphan[7..]));
    std::fs::write(&stray, b"partial").unwrap();

    // Within the grace period nothing is collected.
    let r = retention::reap_cas(&t.st, now_ms() - 3600 * 1000, false)
        .await
        .unwrap();
    assert_eq!(r, (0, 0));
    assert!(stray.exists());
    assert!(t.st.cas_get(&orphan).await.is_ok());

    // Two hours later (grace 1 h): the orphan and the stray file go, the schema text stays,
    // and only the expired housekeeping records are dropped.
    let later = now_ms() + 2 * 3600 * 1000;
    let dry = retention::reap(&t.st, later, true).await.unwrap();
    assert_eq!(dry.cas_objects, 1, "{dry:?}");
    assert!(
        t.st.cas_get(&orphan).await.is_ok(),
        "a dry run deletes nothing"
    );
    // While a backup copies the store, nothing is deleted from it.
    let marker = cas_dir(&t).join(retention::BACKUP_MARKER);
    std::fs::write(&marker, b"").unwrap();
    assert!(retention::backup_running(&t.st));
    let paused = retention::reap_cas(&t.st, later - 3600 * 1000, false)
        .await
        .unwrap();
    assert_eq!(paused, (0, 0));
    assert!(t.st.cas_get(&orphan).await.is_ok());
    std::fs::remove_file(&marker).unwrap();
    let r = retention::reap(&t.st, later, false).await.unwrap();
    assert_eq!(r.cas_objects, 1, "{r:?}");
    assert_eq!(r.tmp_files, 1, "{r:?}");
    assert_eq!(r.idempotency, 1, "{r:?}");
    assert_eq!(r.deliveries, 1, "{r:?}");
    assert_eq!(t.st.cas_get(&orphan).await.unwrap_err().code, "NOT_FOUND");
    assert!(!stray.exists());
    assert!(t.st.cas_get(&referenced).await.is_ok());
    // The fresh records still work: a replay of the fresh delivery is refused.
    assert!(!t.st.db.record_delivery("github:fresh").await.unwrap());
    assert!(t.st.db.record_delivery("github:old").await.unwrap());
    // The collection itself is audited instance-wide.
    let audit =
        t.st.db
            .list("audit", Some(retention::INSTANCE), None, 10)
            .await
            .unwrap();
    assert!(
        audit.iter().any(|a| a["action"] == "cas.collect"),
        "{audit:?}"
    );
}

/// Writers of the same digest racing the collector never lose the object: each writer
/// either sees its pin respected (the collector skips the object) or re-creates the object
/// after the collector deleted it. In the PostgreSQL suite the writer and the collector
/// are two server states (processes) sharing the metadata database and the CAS volume.
#[tokio::test(flavor = "multi_thread")]
async fn collection_never_loses_an_object_written_during_it() {
    let d = tmp("gcrace");
    let collector = app_idle_in(d.clone(), json!({})).await;
    let writer = if pg_suite() {
        Some(app_idle_in(d, json!({})).await)
    } else {
        None
    };
    let writer_st = writer
        .as_ref()
        .map_or(collector.st.clone(), |w| w.st.clone());
    for i in 0..40 {
        let bytes = format!("unreferenced blob {i}").into_bytes();
        let digest = collector.st.cas_put(&bytes).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(3)).await;
        let cutoff = now_ms();
        let st = collector.st.clone();
        let gc = tokio::spawn(async move { retention::reap_cas(&st, cutoff, false).await });
        let ws = writer_st.clone();
        let b = bytes.clone();
        let w = tokio::spawn(async move { ws.cas_put(&b).await });
        if i % 2 == 0 {
            tokio::task::yield_now().await;
        }
        let written = w.await.unwrap().unwrap();
        gc.await.unwrap().unwrap();
        assert_eq!(written, digest);
        assert_eq!(
            writer_st.cas_get(&digest).await.map_err(|p| p.message),
            Ok(bytes),
            "round {i}: an object written during collection was lost"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn retention_and_maintenance_settings_are_bounded() {
    let d = tmp("retcfg");
    for bad in [
        json!({"defaults": {"evidenceDays": 30, "rawDays": 7, "auditDays": 30}}),
        json!({"min": {"evidenceDays": 1, "rawDays": 0, "auditDays": 10}}),
        json!({"casGraceSecs": 5}),
        json!({"deliveryDays": 0}),
    ] {
        let cfg: state::Config =
            serde_json::from_value(json!({"dataDir": d.to_string_lossy(), "retention": bad}))
                .unwrap();
        assert!(state::AppState::new(cfg).await.is_err(), "{bad}");
    }
    let p = json!({"policy": {"retention": {"evidenceDays": 9999, "rawDays": 7, "auditDays": 1}}});
    let pol = retention::RetentionConfig::default().effective(Some(&p));
    assert_eq!((pol.evidence_days, pol.audit_days), (3650, 90));
}
