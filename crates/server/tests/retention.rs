//! Retention expiry, legal hold and delete/revoke cascades (CL-FR-37, CL-T-33), with an
//! injected clock: `retention::run(st, now, dry_run)` expires as of `now`.
mod common;

use axum::http::StatusCode;
use common::*;
use contractlens_server::db::now_ms;
use contractlens_server::retention::{self, DAY_MS};
use serde_json::{Value, json};

async fn audit_actions(t: &T, pid: &str) -> Vec<String> {
    t.st.db
        .list("audit", Some(pid), None, 10_000)
        .await
        .unwrap()
        .iter()
        .map(|a| a["action"].as_str().unwrap_or("").to_string())
        .collect()
}

async fn status(t: &T, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let (s, v, _) = t.req(method, uri, body, &[]).await;
    (s, v)
}

#[tokio::test(flavor = "multi_thread")]
async fn evidence_expires_and_a_purged_proof_never_opens_the_gate() {
    let t = app("retain", json!({})).await;
    let (pid, mid) = setup(&t).await;
    let (vid, job) = verified_version(&t, &mid).await;
    let jid = job["id"].as_str().unwrap().to_string();
    let b = t
        .ok("POST", &format!("/v1/mapping-versions/{vid}/bundle"), None)
        .await;
    let bid = b["id"].as_str().unwrap().to_string();
    let zip = b["sha256"].as_str().unwrap().to_string();
    let schemas = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let rid = schemas["items"][0]["latestRevisionId"]
        .as_str()
        .unwrap()
        .to_string();
    let text = t
        .ok("GET", &format!("/v1/schema-revisions/{rid}"), None)
        .await["textRef"]
        .as_str()
        .unwrap()
        .to_string();
    let smt: Vec<String> = job["result"]["report"]["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["smtRef"].as_str().map(String::from))
        .collect();

    // A tampered bundle object is an error, never corrupted bytes.
    if let Some(dir) = t.st.cas.dir() {
        let p = dir.join(&zip[7..]);
        let good = std::fs::read(&p).unwrap();
        std::fs::write(&p, b"PK not the bundle").unwrap();
        let (s, e) = status(&t, "GET", &format!("/v1/bundles/{bid}/download"), None).await;
        assert_eq!(
            (s, e["code"].as_str()),
            (StatusCode::INTERNAL_SERVER_ERROR, Some("INTERNAL_ERROR"))
        );
        std::fs::write(&p, good).unwrap();
    }

    // Nothing expires before its time.
    let r = retention::run(&t.st, now_ms() + 6 * DAY_MS, false)
        .await
        .unwrap();
    assert_eq!(r.sweep.expired.jobs, 0, "{r:?}");
    assert_eq!(r.sweep.expired.bundles, 0, "{r:?}");

    // 8 days later the raw schema texts are gone (rawDays 7); evidence stays (30 days).
    let r = retention::run(&t.st, now_ms() + 8 * DAY_MS, false)
        .await
        .unwrap();
    assert_eq!(r.sweep.expired.schema_texts, 2, "{r:?}");
    assert_eq!(r.sweep.expired.jobs, 0, "{r:?}");
    let rev = t
        .ok("GET", &format!("/v1/schema-revisions/{rid}"), None)
        .await;
    assert!(rev["textRef"].is_null() && rev["ir"].is_object(), "{rev}");
    // The run's clock is 8 days ahead, so the text's CAS object is past the grace period
    // and unreferenced: collected in the same run.
    assert!(r.reap.cas_objects >= 2, "{r:?}");
    assert_eq!(t.st.cas_get(&text).await.unwrap_err().code, "NOT_FOUND");

    // 31 days later: job results, events and bundles are tombstones.
    let later = now_ms() + 31 * DAY_MS;
    let dry = retention::run(&t.st, later, true).await.unwrap();
    assert_eq!(
        (dry.sweep.expired.jobs, dry.sweep.expired.bundles),
        (1, 1),
        "{dry:?}"
    );
    assert!(t.ok("GET", &format!("/v1/bundles/{bid}"), None).await["sha256"].is_string());
    let r = retention::run(&t.st, later, false).await.unwrap();
    assert_eq!(r.sweep.expired.bundles, 1, "{r:?}");
    assert_eq!(r.sweep.expired.jobs, 1, "{r:?}");
    let j = t
        .ok("GET", &format!("/v1/verification-jobs/{jid}"), None)
        .await;
    assert!(j["result"].is_null() && j["purgedAt"].is_number(), "{j}");
    assert_eq!(j["purgedVerdict"], "verified");
    assert!(j["staleAt"].is_number(), "{j}");
    assert_eq!(t.st.db.events(&jid, 0).await.unwrap().len(), 0);
    let bt = t.ok("GET", &format!("/v1/bundles/{bid}"), None).await;
    assert!(bt["sha256"].is_null() && bt["purgedAt"].is_number(), "{bt}");
    let (s, _) = status(&t, "GET", &format!("/v1/bundles/{bid}/download"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    // The CAS objects are unreferenced now and were collected in the same run.
    for d in std::iter::once(&zip)
        .chain(&smt)
        .chain(std::iter::once(&text))
    {
        assert_eq!(t.st.cas_get(d).await.unwrap_err().code, "NOT_FOUND", "{d}");
    }
    // Fail closed: the purged proof opens neither gate; approvals and revisions remain.
    for path in ["compile", "bundle"] {
        let (s, e) = status(
            &t,
            "POST",
            &format!("/v1/mapping-versions/{vid}/{path}"),
            Some(json!({})),
        )
        .await;
        assert_eq!(
            (s, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("APPROVAL_REQUIRED")),
            "{path}: {e}"
        );
    }
    let (s, e) = status(
        &t,
        "POST",
        &format!("/v1/mapping-versions/{vid}/bundle"),
        Some(json!({"verificationJobId": jid})),
    )
    .await;
    assert_eq!(e["code"], "APPROVAL_REQUIRED", "{s} {e}");
    let v = t
        .ok("GET", &format!("/v1/mapping-versions/{vid}"), None)
        .await;
    assert!(
        v["revokedAt"].is_null() && v["approvedBy"].is_string(),
        "{v}"
    );
    assert!(
        audit_actions(&t, &pid)
            .await
            .contains(&"retention.expire".to_string())
    );
    // Verifying again restores the gate.
    let job2 = t
        .ok(
            "POST",
            &format!("/v1/mapping-versions/{vid}/verification-jobs"),
            None,
        )
        .await;
    assert_eq!(
        t.wait(job2["id"].as_str().unwrap()).await["result"]["verdict"],
        "verified"
    );
    let (s, e) = status(
        &t,
        "POST",
        &format!("/v1/mapping-versions/{vid}/bundle"),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::CREATED, "{e}");

    // 91 days later the old audit records are gone; the expiry run is audited again.
    let r = retention::run(&t.st, now_ms() + 91 * DAY_MS, false)
        .await
        .unwrap();
    assert!(r.sweep.expired.audit_events > 0, "{r:?}");
    let left = audit_actions(&t, &pid).await;
    assert!(!left.contains(&"mapping.approve".to_string()), "{left:?}");
    assert!(left.contains(&"retention.expire".to_string()), "{left:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_legal_hold_keeps_everything_and_blocks_deletion() {
    let t = app_idle(
        "hold",
        json!({"mode": "team", "auth": team_tokens(&["olga", "adam"])}),
    )
    .await;
    let o = bearer("olga");
    let a = bearer("adam");
    let h = |who: &str| -> Vec<(&'static str, String)> { vec![("authorization", who.to_string())] };
    let call = async |who: &str, m: &str, uri: &str, body: Option<Value>| {
        let hs = h(who);
        let hs: Vec<(&str, &str)> = hs.iter().map(|(k, v)| (*k, v.as_str())).collect();
        t.req(m, uri, body, &hs).await
    };
    let (_, p, _) = call(&o, "POST", "/v1/projects", Some(json!({"name": "held"}))).await;
    let pid = p["id"].as_str().unwrap().to_string();
    call(
        &o,
        "POST",
        &format!("/v1/projects/{pid}/members"),
        Some(json!({"principal": "adam", "role": "Admin"})),
    )
    .await;
    let (s, _, _) = call(
        &o,
        "POST",
        &format!("/v1/projects/{pid}/schemas"),
        Some(json!({"name": "erp", "format": "jsonschema", "text": ORDER})),
    )
    .await;
    assert_eq!(s, StatusCode::CREATED);

    // Only an Owner places or releases a hold; a reason is required.
    let uri = format!("/v1/projects/{pid}/legal-hold");
    let (s, _, _) = call(
        &a,
        "POST",
        &uri,
        Some(json!({"hold": true, "reason": "litigation"})),
    )
    .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _, _) = call(&o, "POST", &uri, Some(json!({"hold": true, "reason": " "}))).await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    let (s, v, _) = call(
        &o,
        "POST",
        &uri,
        Some(json!({"hold": true, "reason": "litigation 42"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["legalHold"]["setBy"], "olga");

    // Expiry skips the project, deletion is refused, even far in the future.
    let r = retention::run(&t.st, now_ms() + 400 * DAY_MS, false)
        .await
        .unwrap();
    assert_eq!(r.sweep.held, 1, "{r:?}");
    let (_, schemas, _) = call(&o, "GET", &format!("/v1/projects/{pid}/schemas"), None).await;
    let sid = schemas["items"][0]["id"].as_str().unwrap().to_string();
    let rid = schemas["items"][0]["latestRevisionId"]
        .as_str()
        .unwrap()
        .to_string();
    let (_, rev, _) = call(&o, "GET", &format!("/v1/schema-revisions/{rid}"), None).await;
    assert!(
        rev["textRef"].is_string(),
        "the raw text is kept under hold: {rev}"
    );
    assert!(
        audit_actions(&t, &pid)
            .await
            .contains(&"project.create".to_string())
    );
    for uri in [format!("/v1/projects/{pid}"), format!("/v1/schemas/{sid}")] {
        let (s, e, _) = call(&o, "DELETE", &uri, None).await;
        assert_eq!(
            (s, e["code"].as_str()),
            (StatusCode::CONFLICT, Some("CONFLICT")),
            "{uri}: {e}"
        );
    }

    // Releasing the hold is audited; then the Owner (not an Admin) may delete the project.
    let (s, _, _) = call(
        &o,
        "POST",
        &uri,
        Some(json!({"hold": false, "reason": "case closed"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    let acts = audit_actions(&t, &pid).await;
    assert!(
        acts.contains(&"project.legal_hold.set".to_string())
            && acts.contains(&"project.legal_hold.release".to_string()),
        "{acts:?}"
    );
    let (s, _, _) = call(&a, "DELETE", &format!("/v1/projects/{pid}"), None).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v, _) = call(&o, "DELETE", &format!("/v1/projects/{pid}"), None).await;
    assert_eq!(s, StatusCode::OK, "{v}");
    for uri in [
        format!("/v1/projects/{pid}"),
        format!("/v1/schemas/{sid}"),
        format!("/v1/schema-revisions/{rid}"),
    ] {
        let (s, _, _) = call(&o, "GET", &uri, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
    }
    // The audit trail outlives the project for the audit retention period.
    let acts = audit_actions(&t, &pid).await;
    assert!(acts.contains(&"project.delete".to_string()), "{acts:?}");
    let (_, list, _) = call(&o, "GET", "/v1/projects", None).await;
    assert!(list["items"].as_array().unwrap().is_empty(), "{list}");
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_schema_cascades_only_when_asked() {
    let t = app("delschema", json!({})).await;
    let (pid, mid) = setup(&t).await;
    let (vid, job) = verified_version(&t, &mid).await;
    let jid = job["id"].as_str().unwrap().to_string();
    let b = t
        .ok("POST", &format!("/v1/mapping-versions/{vid}/bundle"), None)
        .await;
    let bid = b["id"].as_str().unwrap().to_string();
    let schemas = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    let erp = schemas["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "erp")
        .unwrap()
        .clone();
    let sid = erp["id"].as_str().unwrap().to_string();
    let rid = erp["latestRevisionId"].as_str().unwrap().to_string();

    let (s, e) = status(&t, "DELETE", &format!("/v1/schemas/{sid}"), None).await;
    assert_eq!(s, StatusCode::CONFLICT, "{e}");
    assert!(
        e["detail"].as_str().unwrap().contains("cascade=true"),
        "{e}"
    );
    assert_eq!(
        t.ok("GET", &format!("/v1/schemas/{sid}"), None).await["id"],
        json!(sid)
    );

    let v = t
        .ok("DELETE", &format!("/v1/schemas/{sid}?cascade=true"), None)
        .await;
    assert!(
        v["deleted"]["mapping_version"].as_u64().unwrap() >= 1,
        "{v}"
    );
    for uri in [
        format!("/v1/schemas/{sid}"),
        format!("/v1/schema-revisions/{rid}"),
        format!("/v1/mappings/{mid}"),
        format!("/v1/mapping-versions/{vid}"),
        format!("/v1/verification-jobs/{jid}"),
        format!("/v1/bundles/{bid}"),
    ] {
        let (s, _) = status(&t, "GET", &uri, None).await;
        assert_eq!(s, StatusCode::NOT_FOUND, "{uri}");
    }
    assert_eq!(t.st.db.events(&jid, 0).await.unwrap().len(), 0);
    // The other schema stays; the deletion is audited.
    let left = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    assert_eq!(left["items"].as_array().unwrap().len(), 1, "{left}");
    assert!(
        audit_actions(&t, &pid)
            .await
            .contains(&"schema.delete".to_string())
    );
    // No dangling CAS reference remains: everything left that refers into the CAS resolves.
    let live = t.st.db.live_cas_refs().await.unwrap();
    for d in &live {
        assert!(t.st.cas_get(d).await.is_ok(), "dangling {d}");
    }
    // The bundle object is unreferenced now; the reaper takes it after the grace period.
    let r = retention::reap(&t.st, now_ms() + 2 * 3600 * 1000, false)
        .await
        .unwrap();
    assert!(r.cas_objects >= 1, "{r:?}");
    assert_eq!(
        t.st.cas_get(b["sha256"].as_str().unwrap())
            .await
            .unwrap_err()
            .code,
        "NOT_FOUND"
    );

    // A bundle can be deleted on its own.
    let (vid2, _) = verified_version(&t, &setup_second(&t, &pid).await).await;
    let b2 = t
        .ok("POST", &format!("/v1/mapping-versions/{vid2}/bundle"), None)
        .await;
    let b2id = b2["id"].as_str().unwrap();
    t.ok("DELETE", &format!("/v1/bundles/{b2id}"), None).await;
    let (s, _) = status(&t, "GET", &format!("/v1/bundles/{b2id}"), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    assert!(
        audit_actions(&t, &pid)
            .await
            .contains(&"bundle.delete".to_string())
    );
}

/// Re-create the source schema and the mapping after a cascade deleted them.
async fn setup_second(t: &T, pid: &str) -> String {
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/schemas"),
        Some(json!({"name": "erp", "format": "jsonschema", "text": ORDER})),
    )
    .await;
    let m = t
        .ok(
            "POST",
            &format!("/v1/projects/{pid}/mappings"),
            Some(json!({"text": LOSSY})),
        )
        .await;
    m["mapping"]["id"].as_str().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn project_retention_is_configurable_within_limits_and_audited() {
    let t = app_idle("retpol", json!({})).await;
    let (pid, _) = setup(&t).await;
    let uri = format!("/v1/projects/{pid}/retention");
    let v = t.ok("GET", &uri, None).await;
    assert_eq!(
        v["policy"],
        json!({"evidenceDays": 30, "rawDays": 7, "auditDays": 90})
    );
    assert!(v["legalHold"].is_null());
    for bad in [
        json!({"evidenceDays": 30, "rawDays": 7, "auditDays": 30}),
        json!({"evidenceDays": 0, "rawDays": 7, "auditDays": 90}),
        json!({"evidenceDays": 30, "rawDays": 99, "auditDays": 90}),
        json!({"evidenceDays": 30, "rawDays": 7}),
    ] {
        let (s, e, _) = t.req("PUT", &uri, Some(bad.clone()), &[]).await;
        assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {e}");
    }
    let v = t
        .ok(
            "PUT",
            &uri,
            Some(json!({"evidenceDays": 2, "rawDays": 0, "auditDays": 365})),
        )
        .await;
    assert_eq!(v["policy"]["evidenceDays"], 2);
    assert!(
        audit_actions(&t, &pid)
            .await
            .contains(&"project.retention".to_string())
    );
    // rawDays 0: raw texts go at the next run.
    let r = retention::run(&t.st, now_ms() + 1000, false).await.unwrap();
    assert_eq!(r.sweep.expired.schema_texts, 2, "{r:?}");

    // Operators may trigger a run (counts only); other callers may not.
    let tt = app_idle("retop", json!({"mode": "team", "auth": {"tokens": [
        {"sha256": contractlens_server::auth::token_hash("op-token"), "principal": "op", "operator": true},
        {"sha256": contractlens_server::auth::token_hash("dev-token"), "principal": "dev"}]}})).await;
    let (s, _, _) = tt
        .req(
            "POST",
            "/v1/maintenance/run",
            Some(json!({"dryRun": true})),
            &[("authorization", "Bearer dev-token")],
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, v, _) = tt
        .req(
            "POST",
            "/v1/maintenance/run",
            Some(json!({"dryRun": true})),
            &[("authorization", "Bearer op-token")],
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["dryRun"], json!(true));
}

#[tokio::test(flavor = "multi_thread")]
async fn retention_periods_are_one_versioned_part_of_the_project_policy() {
    let t = app_idle(
        "retone",
        json!({"retention": {"defaults": {"evidenceDays": 20, "rawDays": 3, "auditDays": 120}}}),
    )
    .await;
    let (pid, _) = setup(&t).await;
    let (policy, retention) = (
        format!("/v1/projects/{pid}/policy"),
        format!("/v1/projects/{pid}/retention"),
    );
    // A new project starts with the server's periods, reported the same way by both.
    let want = json!({"evidenceDays": 20, "rawDays": 3, "auditDays": 120});
    let p1 = t.ok("GET", &policy, None).await;
    assert_eq!(p1["retention"], want);
    assert_eq!(t.ok("GET", &retention, None).await["policy"], want);
    // The policy update obeys the same server limits as the retention endpoint.
    let (s, e) = status(
        &t,
        "PUT",
        &policy,
        Some(json!({"retention": {"evidenceDays": 20, "rawDays": 3, "auditDays": 30}})),
    )
    .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY, "{e}");
    // A change through either endpoint is one policy version and is what expiry applies.
    let v = t
        .ok(
            "PUT",
            &retention,
            Some(json!({"evidenceDays": 5, "rawDays": 1, "auditDays": 90})),
        )
        .await;
    assert_eq!(v["policy"]["evidenceDays"], 5);
    let p2 = t.ok("GET", &policy, None).await;
    assert_eq!(
        (&p2["version"], &p2["retention"]),
        (&json!(2), &v["policy"])
    );
    assert_ne!(p2["hash"], p1["hash"]);
    t.ok(
        "PUT",
        &policy,
        Some(json!({"retention": {"evidenceDays": 5, "rawDays": 30, "auditDays": 90}})),
    )
    .await;
    let r = retention::run(&t.st, now_ms() + 10 * DAY_MS, false)
        .await
        .unwrap();
    assert_eq!(r.sweep.expired.schema_texts, 0, "{r:?}");

    // A policy or membership change leaves a legal hold in place.
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/legal-hold"),
        Some(json!({"hold": true, "reason": "litigation"})),
    )
    .await;
    t.ok("PUT", &policy, Some(json!({"strictGate": true})))
        .await;
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/members"),
        Some(json!({"principal": "rita", "role": "Reviewer"})),
    )
    .await;
    let v = t.ok("GET", &retention, None).await;
    assert_eq!(v["legalHold"]["reason"], "litigation", "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn expiry_and_deletion_give_storage_quota_back_and_take_reviewed_semantics_along() {
    let t = app_idle("retquota", json!({})).await;
    let (pid, _) = setup(&t).await;
    let used = async || {
        t.ok("GET", &format!("/v1/projects/{pid}/quota"), None)
            .await["usage"]["storageBytes"]
            .as_u64()
            .unwrap()
    };
    let before = used().await;
    let r = retention::run(&t.st, now_ms() + 8 * DAY_MS, false)
        .await
        .unwrap();
    assert_eq!(r.sweep.expired.schema_texts, 2, "{r:?}");
    assert_eq!(used().await, before - (ORDER.len() + INVOICE.len()) as u64);

    let schemas = t
        .ok("GET", &format!("/v1/projects/{pid}/schemas"), None)
        .await;
    for s in schemas["items"].as_array().unwrap() {
        let rid = s["latestRevisionId"].as_str().unwrap();
        let field = if s["name"] == "erp" {
            "Order.id"
        } else {
            "Invoice.ref"
        };
        t.ok(
            "POST",
            &format!("/v1/schema-revisions/{rid}/annotation-sets"),
            Some(json!({"fields": {field: {"identity": true}}})),
        )
        .await;
    }
    for s in schemas["items"].as_array().unwrap() {
        let sid = s["id"].as_str().unwrap();
        t.ok("DELETE", &format!("/v1/schemas/{sid}?cascade=true"), None)
            .await;
    }
    assert_eq!(used().await, 0, "every revision is gone");
    for kind in ["annset", "schema_revision", "mapping_revision"] {
        let left = t.st.db.list(kind, Some(&pid), None, 10).await.unwrap();
        assert!(left.is_empty(), "{kind}: {left:?}");
    }
    // Deleting the project leaves no quota record or token behind, only the audit trail.
    t.ok(
        "POST",
        &format!("/v1/projects/{pid}/service-principals"),
        Some(json!({"name": "ci", "role": "Service"})),
    )
    .await;
    t.ok("DELETE", &format!("/v1/projects/{pid}"), None).await;
    for kind in t.st.db.kinds().await.unwrap() {
        let left = t.st.db.list(&kind, Some(&pid), None, 10).await.unwrap();
        assert!(kind == "audit" || left.is_empty(), "{kind}: {left:?}");
    }
}
