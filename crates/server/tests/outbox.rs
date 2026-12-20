//! Transactional outbox: job state changes and events are stored with their outbox entries,
//! and a deduplicating sink receives each entry exactly once across dispatcher restarts
//! (CL-NFR-16). Runs on the file store, or on PostgreSQL in the PostgreSQL suite.
mod common;

use common::*;
use contractlens_server::db::OutboxEntry;
use contractlens_server::outbox::{Sink, dispatch_once};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Mutex;

/// A sink that deduplicates by `dedup_key` and counts raw deliveries.
#[derive(Default)]
struct Dedup {
    seen: Mutex<BTreeMap<String, serde_json::Value>>,
    raw: Mutex<usize>,
}

impl Sink for Dedup {
    async fn deliver(&self, e: &OutboxEntry) -> Result<(), String> {
        *self.raw.lock().unwrap() += 1;
        self.seen
            .lock()
            .unwrap()
            .entry(e.dedup_key.clone())
            .or_insert_with(|| e.body.clone());
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn each_job_event_reaches_a_deduplicating_sink_once_across_restarts() {
    let d = tmp("outbox");
    let t = app_idle_in(d.clone(), json!({})).await;
    let (_, mid) = setup(&t).await;
    let vid = approve_latest(&t, &mid).await;
    let uri = format!("/v1/mapping-versions/{vid}/verification-jobs");
    let a = t.ok("POST", &uri, None).await;
    let b = t.ok("POST", &uri, None).await;
    t.ok(
        "POST",
        &format!("/v1/verification-jobs/{}/cancel", b["id"].as_str().unwrap()),
        None,
    )
    .await;
    // queued (a), queued (b), cancel_requested + cancelled (b): stored with the jobs.
    let pending = t.st.db.outbox().await.unwrap();
    assert_eq!(pending.len(), 4, "{pending:?}");
    assert!(
        pending
            .iter()
            .all(|e| e.topic == "job.event" && e.delivered_at.is_none())
    );
    for e in &pending {
        // Identifiers and states only: never inputs, results or schema text.
        let keys: Vec<&str> = e
            .body
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert!(
            keys.iter()
                .all(|k| ["jobId", "projectId", "kind", "seq", "event", "state", "at"].contains(k)),
            "{keys:?}"
        );
    }

    // A dispatcher delivers two entries and stops before acknowledging them.
    let sink = Dedup::default();
    let claimed = t.st.db.outbox_claim("dispatcher-1", 2, 1).await.unwrap();
    assert_eq!(claimed.len(), 2);
    for e in &claimed {
        sink.deliver(e).await.unwrap();
    }
    drop(t);

    // After a restart another dispatcher takes over once the claims lapsed.
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    let t = app_idle_in(d, json!({})).await;
    let r = dispatch_once(&t.st.db, &sink, "dispatcher-2", 100, 60_000)
        .await
        .unwrap();
    assert_eq!((r.delivered, r.failed), (4, 0));
    assert_eq!(
        *sink.raw.lock().unwrap(),
        6,
        "two entries were delivered twice"
    );
    let seen = sink.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 4, "{seen:?}");
    let ja = a["id"].as_str().unwrap();
    assert!(seen.contains_key(&format!("job:{ja}:1")), "{seen:?}");
    // Nothing is delivered again, and a stale dispatcher cannot acknowledge.
    let r = dispatch_once(&t.st.db, &sink, "dispatcher-3", 100, 60_000)
        .await
        .unwrap();
    assert_eq!(r.delivered, 0);
    assert!(
        !t.st
            .db
            .outbox_ack(claimed[0].id, "dispatcher-1")
            .await
            .unwrap()
    );
    assert!(
        t.st.db
            .outbox()
            .await
            .unwrap()
            .iter()
            .all(|e| e.delivered_at.is_some())
    );
}
