//! Outbox dispatcher (§17.3 "outbox for state and events, at-least-once delivery with
//! dedup"; CL-NFR-16).
//!
//! Job state changes and their events are written in one transaction together with an
//! outbox entry (`Db::put_with_events`, `Db::update_with_events`). A dispatcher claims
//! pending entries with a lease, hands each to a sink and acknowledges it afterwards. A
//! dispatcher that stops between delivery and acknowledgement leaves the claim to expire,
//! and the entry is delivered again: delivery is at least once, never exactly once, and
//! sinks deduplicate by `dedup_key` (`job:<id>:<seq>`). Entries carry identifiers and
//! states only, never inputs, results or schema text.
//!
//! No outbound notifier (CI status, outgoing webhooks) ships yet, so the server starts no
//! dispatcher by default; undelivered entries expire after `retention.outboxDays`.
use crate::db::{Db, OutboxEntry};

/// Where outbox entries go. `deliver` may be called more than once for one entry.
pub trait Sink: Send + Sync {
    fn deliver(
        &self,
        entry: &OutboxEntry,
    ) -> impl std::future::Future<Output = Result<(), String>> + Send;
}

/// What one dispatch pass did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dispatched {
    pub delivered: usize,
    pub failed: usize,
}

/// Claim up to `batch` pending entries for `owner` (lease `lease_ms`), deliver them in
/// order and acknowledge each delivered one. A failed delivery stays pending and is retried
/// once its claim expires.
pub async fn dispatch_once<S: Sink>(
    db: &Db,
    sink: &S,
    owner: &str,
    batch: usize,
    lease_ms: u64,
) -> Result<Dispatched, String> {
    let mut out = Dispatched::default();
    for e in db.outbox_claim(owner, batch, lease_ms).await? {
        match sink.deliver(&e).await {
            Ok(()) => {
                db.outbox_ack(e.id, owner).await?;
                out.delivered += 1;
            }
            Err(err) => {
                tracing::warn!(entry = %e.dedup_key, error = %crate::telemetry::redact(&err), "outbox delivery failed; it will be retried");
                out.failed += 1;
            }
        }
    }
    Ok(out)
}

/// Run a dispatcher for `sink` until the process stops (poll interval 500 ms).
pub fn spawn<S: Sink + 'static>(db: Db, sink: S, owner: String) {
    tokio::spawn(async move {
        loop {
            match dispatch_once(&db, &sink, &owner, 100, 60_000).await {
                Ok(d) if d.delivered + d.failed > 0 => continue,
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!(%owner, error = %crate::telemetry::redact(&e), "outbox dispatch failed")
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
    });
}
