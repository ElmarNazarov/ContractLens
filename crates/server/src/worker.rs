//! Durable job worker: claims jobs fairly across projects with a lease, runs verification,
//! compilation or bundle replay in a blocking task (and webhook-queued drift checks),
//! streams per-obligation progress events and honours cancellation.
//! Jobs whose lease expires (worker crash) are reclaimed by any worker. Every write a worker
//! makes to a job is fenced by its lease: once another worker holds the job, the old one
//! stops and its results are dropped.
//! A draining worker (SIGTERM) claims nothing more, lets running jobs finish within the drain
//! timeout and then hands them back to the queue: state `queued`, no lease, a `released`
//! event, and the attempt not counted against the retry budget (CL-NFR-16).
use crate::db::now_ms;
use crate::state::St;
use contractlens_core::ir::TransformIr;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::watch;
use tracing::Instrument;

const MAX_ATTEMPTS: u64 = 3;

struct Shared {
    stop: watch::Sender<bool>,
    grace_ms: AtomicU64,
}

/// Handle on a pool of worker loops. Dropping it leaves the loops running.
pub struct Workers {
    shared: Arc<Shared>,
    handles: Vec<tokio::task::JoinHandle<()>>,
}

impl Workers {
    /// Stop claiming; running jobs get `grace` to finish, then their leases are released.
    /// Returns once every loop has stopped.
    pub async fn drain(self, grace: Duration) {
        self.shared
            .grace_ms
            .store(grace.as_millis() as u64, Ordering::SeqCst);
        self.shared.stop.send_replace(true);
        for h in self.handles {
            let _ = h.await;
        }
    }
}

/// Wait `d`, or less if the drain begins.
async fn idle(shared: &Shared, d: Duration) {
    let mut rx = shared.stop.subscribe();
    tokio::select! {
        _ = tokio::time::sleep(d) => {}
        _ = rx.wait_for(|s| *s) => {}
    }
}

/// Resolves `grace` after the drain began (never while the pool runs normally).
async fn release_deadline(shared: &Shared) {
    let mut rx = shared.stop.subscribe();
    let _ = rx.wait_for(|s| *s).await;
    tokio::time::sleep(Duration::from_millis(
        shared.grace_ms.load(Ordering::SeqCst),
    ))
    .await;
}

pub fn spawn(st: St) -> Workers {
    let shared = Arc::new(Shared {
        stop: watch::channel(false).0,
        grace_ms: AtomicU64::new(0),
    });
    let handles = (0..st.cfg.workers.max(1))
        .map(|n| {
            let st = st.clone();
            let shared = shared.clone();
            tokio::spawn(async move {
                let me = format!("{}-{n}", st.worker_id);
                let cap = st.cfg.quotas.max_running_jobs_per_project.max(1);
                loop {
                    if *shared.stop.borrow() {
                        break;
                    }
                    match st.db.claim_job_capped(&me, st.cfg.lease_ms, cap).await {
                        Ok(Some(job)) => run(&st, &shared, job).await,
                        Ok(None) => idle(&shared, Duration::from_millis(250)).await,
                        Err(e) => {
                            tracing::warn!(worker = %me, error = %crate::telemetry::redact(&e), "claim failed");
                            idle(&shared, Duration::from_secs(2)).await;
                        }
                    }
                }
            })
        })
        .collect();
    Workers { shared, handles }
}

async fn event(st: &St, id: &str, v: Value) {
    if let Err(e) = st.db.append_event(id, v).await {
        tracing::warn!(job_id = %id, error = %crate::telemetry::redact(&e), "event not recorded");
    }
}

fn owned_by(j: &Value, owner: &str) -> bool {
    j["state"] == "running" && j["lease"]["owner"] == owner
}

/// Write the terminal state of a job this worker still holds the lease of together with its
/// terminal event (one transaction, with the outbox entry). Returns false (and writes
/// nothing) when the lease was lost.
pub async fn finish(
    st: &St,
    id: &str,
    owner: &str,
    state: &str,
    result: Value,
    error: Value,
) -> bool {
    let err = error.clone();
    let written = st
        .db
        .update_with_events(
            "job",
            id,
            |j| {
                if !owned_by(j, owner) {
                    return false;
                }
                j["state"] = json!(state);
                j["result"] = result;
                j["error"] = err;
                j["finishedAt"] = now_ms().into();
                j["lease"] = Value::Null;
                true
            },
            |_| vec![json!({"type": state, "at": now_ms(), "error": error})],
        )
        .await;
    match written {
        Ok(Some(_)) => true,
        Ok(None) => {
            tracing::warn!(job_id = %id, worker = %owner, "lease lost; result dropped");
            false
        }
        Err(e) => {
            tracing::error!(job_id = %id, error = %crate::telemetry::redact(&e), "terminal state not written");
            false
        }
    }
}

/// Hand a job this worker still holds back to the queue (drain): state `queued`, lease
/// cleared, the attempt not counted. Lease-fenced like [`finish`]; false when the lease was
/// already lost (then another worker owns the job and nothing is written).
pub async fn release(st: &St, id: &str, owner: &str) -> bool {
    let released = st
        .db
        .update_with_events(
            "job",
            id,
            |j| {
                if !owned_by(j, owner) {
                    return false;
                }
                j["state"] = json!("queued");
                j["lease"] = Value::Null;
                j["attempts"] = j["attempts"].as_u64().unwrap_or(1).saturating_sub(1).into();
                j["releases"] = (j["releases"].as_u64().unwrap_or(0) + 1).into();
                true
            },
            |_| vec![json!({"type": "released", "at": now_ms(), "reason": "worker shutdown"})],
        )
        .await;
    match released {
        Ok(Some(_)) => {
            crate::metrics::job_released();
            tracing::info!(job_id = %id, "job released to the queue (worker draining)");
            true
        }
        Ok(None) => false,
        Err(e) => {
            tracing::error!(job_id = %id, error = %crate::telemetry::redact(&e), "release not written; the lease will expire");
            false
        }
    }
}

fn failure(code: &str, message: impl std::fmt::Display) -> Value {
    json!({"code": code, "message": message.to_string()})
}

/// An engine failure as a job error. The engine has codes of its own (the CLI's), so they go
/// through the same mapping as API problems: job errors use the stable codes only (§17.1).
fn engine_failure(f: contractlens_engine::Failure) -> Value {
    let p = crate::problem::Problem::from(f);
    failure(p.code, p.message)
}

/// Load the mapping versions of a job, re-checking at run time that their approval still
/// stands (a revocation after enqueueing stops the job) and that the stored IR is intact.
async fn load_irs(st: &St, ids: &[Value]) -> Result<Vec<(TransformIr, Value)>, Value> {
    let mut out = vec![];
    for id in ids {
        let v = st
            .db
            .get("mapping_version", id.as_str().unwrap_or(""))
            .await
            .map_err(|e| failure("INTERNAL_ERROR", e))?
            .ok_or_else(|| failure("INTERNAL_ERROR", "mapping version disappeared"))?;
        if v.get("revokedAt").is_some_and(|x| !x.is_null()) {
            return Err(failure(
                "APPROVAL_REQUIRED",
                format!("the approval of mapping version {} was revoked", v["id"]),
            ));
        }
        let ir: TransformIr =
            serde_json::from_value(v["ir"].clone()).map_err(|e| failure("INTERNAL_ERROR", e))?;
        if json!(ir.digest()) != v["irDigest"] {
            return Err(failure(
                "INTERNAL_ERROR",
                "stored IR does not match its digest",
            ));
        }
        out.push((ir, v));
    }
    Ok(out)
}

async fn run(st: &St, shared: &Shared, job: Value) {
    let trace = crate::telemetry::job_trace(&job);
    let span = tracing::info_span!(
        "job",
        job_id = %job["id"].as_str().unwrap_or(""),
        project_id = %job["projectId"].as_str().unwrap_or(""),
        kind = %crate::metrics::one_of(job["kind"].as_str().unwrap_or(""), crate::metrics::JOB_KINDS),
        trace_id = %trace.trace_id,
        span_id = %trace.span_id,
    );
    let start_ns = crate::telemetry::span_start();
    let started = std::time::Instant::now();
    let outcome = run_job(st, shared, &job).instrument(span).await;
    crate::metrics::job_finished(
        job["kind"].as_str().unwrap_or(""),
        outcome,
        started.elapsed().as_secs_f64(),
    );
    crate::telemetry::job_span(trace, &job, outcome, start_ns);
}

/// Run one claimed job; returns its outcome label (`succeeded`, `failed`, `cancelled`,
/// `released` or `lost`).
async fn run_job(st: &St, shared: &Shared, job: &Value) -> &'static str {
    let job = job.clone();
    let id = job["id"].as_str().unwrap_or("").to_string();
    let owner = job["lease"]["owner"].as_str().unwrap_or("").to_string();
    if job["attempts"].as_u64().unwrap_or(0) > MAX_ATTEMPTS {
        finish(
            st,
            &id,
            &owner,
            "failed",
            Value::Null,
            json!({"code": "INTERNAL_ERROR", "message": "job exceeded its retry budget"}),
        )
        .await;
        return "failed";
    }
    if job["cancelRequested"] == json!(true) {
        finish(st, &id, &owner, "cancelled", Value::Null, Value::Null).await;
        return "cancelled";
    }
    let cancel = Arc::new(AtomicBool::new(false));
    st.cancels.lock().await.insert(id.clone(), cancel.clone());
    event(
        st,
        &id,
        json!({"type": "started", "at": now_ms(), "attempt": job["attempts"]}),
    )
    .await;

    // Lease heartbeat and cancellation watcher. It only extends this worker's own lease
    // (never rewrites the rest of the job, so a concurrent cancel is kept); when the lease
    // is gone the run is stopped and its result dropped.
    let lost = Arc::new(AtomicBool::new(false));
    let lease_ms = st.cfg.lease_ms.max(1_000);
    let hb = {
        let st = st.clone();
        let id = id.clone();
        let owner = owner.clone();
        let cancel = cancel.clone();
        let lost = lost.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let j = match st.db.get("job", &id).await {
                    Ok(Some(j)) => j,
                    Ok(None) => return,
                    Err(e) => {
                        tracing::warn!(job_id = %id, error = %crate::telemetry::redact(&e), "heartbeat read failed");
                        continue;
                    }
                };
                if !owned_by(&j, &owner) {
                    lost.store(true, Ordering::SeqCst);
                    cancel.store(true, Ordering::SeqCst);
                    return;
                }
                if j["cancelRequested"] == json!(true) {
                    cancel.store(true, Ordering::SeqCst);
                }
                let exp = j["lease"]["expiresAt"].as_u64().unwrap_or(0);
                if exp < now_ms() + lease_ms / 2 {
                    let renewed = st
                        .db
                        .update("job", &id, |j| {
                            if !owned_by(j, &owner) {
                                return false;
                            }
                            j["lease"]["expiresAt"] = (now_ms() + lease_ms).into();
                            true
                        })
                        .await;
                    match renewed {
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            lost.store(true, Ordering::SeqCst);
                            cancel.store(true, Ordering::SeqCst);
                            return;
                        }
                        Err(e) => {
                            tracing::warn!(job_id = %id, error = %crate::telemetry::redact(&e), "lease renewal failed")
                        }
                    }
                }
            }
        })
    };

    let work = async {
        match job["kind"].as_str() {
            Some("verification") => verify(st, &id, &job, cancel.clone()).await,
            Some("compile") => compile(st, &id, &job).await,
            Some("drift") => drift(st, &job).await,
            Some("bundle_replay") => bundle_replay(st, &job).await,
            _ => Err(json!({"code": "INTERNAL_ERROR", "message": "unknown job kind"})),
        }
    };
    // A drain gives the job `drainTimeoutMs` to finish; after that it goes back to the queue.
    let outcome = tokio::select! {
        o = work => Some(o),
        _ = release_deadline(shared) => None,
    };
    hb.abort();
    st.cancels.lock().await.remove(&id);
    let Some(outcome) = outcome else {
        // Stop the verifier at its next obligation; whatever it still produces is dropped.
        cancel.store(true, Ordering::SeqCst);
        return if release(st, &id, &owner).await {
            "released"
        } else {
            "lost"
        };
    };
    if lost.load(Ordering::SeqCst) {
        tracing::warn!(job_id = %id, worker = %owner, "lease lost; result dropped");
        return "lost";
    }
    let cancelled = cancel.load(Ordering::SeqCst);
    let (state, written) = match outcome {
        Ok(r) if cancelled => (
            "cancelled",
            finish(st, &id, &owner, "cancelled", r, Value::Null).await,
        ),
        Ok(r) => (
            "succeeded",
            finish(st, &id, &owner, "succeeded", r, Value::Null).await,
        ),
        Err(e) => {
            tracing::warn!(job_id = %id, code = %e["code"].as_str().unwrap_or(""), "job failed");
            (
                "failed",
                finish(st, &id, &owner, "failed", Value::Null, e).await,
            )
        }
    };
    if written { state } else { "lost" }
}

async fn verify(st: &St, id: &str, job: &Value, cancel: Arc<AtomicBool>) -> Result<Value, Value> {
    let ids = job["input"]["versionIds"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let irs = load_irs(st, &ids).await?;
    let profile: contractlens_verify::Profile =
        serde_json::from_value(job["input"]["profile"].clone()).unwrap_or_default();
    let samples = job["input"]["samples"].as_u64().unwrap_or(2000) as usize;
    let solver = st.solver.clone();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Value>();
    let irs_only: Vec<TransformIr> = irs.iter().map(|x| x.0.clone()).collect();
    let adapters = contractlens_engine::adapters::adapters_of(st.plugins.values());
    let task = tokio::task::spawn_blocking(move || {
        let _plugins = contractlens_engine::adapters::serve(adapters, Some(cancel.clone()));
        let mut v = contractlens_verify::Verifier::new(solver.as_ref());
        v.profile = profile;
        v.samples = samples;
        v.keep_smt = true;
        v.cancel = Some(cancel);
        let tx2 = tx.clone();
        v.on_result = Some(Box::new(move |n, total, r| {
            let status = serde_json::to_value(r.status).unwrap_or_default();
            crate::metrics::obligation(
                status.as_str().unwrap_or(""),
                r.elapsed_ms,
                r.reason.as_deref(),
                r.witness.as_ref().map(|w| w.validated),
            );
            let _ = tx2.send(json!({"type": "obligation", "at": now_ms(), "index": n, "total": total, "obligation": r.id, "status": r.status,
                                    "empirical": r.empirical.as_ref().map(|e| &e.status), "elapsedMs": r.elapsed_ms}));
        }));
        v.verify_chain(&irs_only)
    });
    let forward = async {
        while let Some(e) = rx.recv().await {
            event(st, id, e).await;
        }
    };
    let (report, _) = tokio::join!(task, forward);
    let report = report.map_err(|e| json!({"code": "INTERNAL_ERROR", "message": e.to_string()}))?;
    // SMT queries go to the CAS; the report keeps their digests.
    let mut rv = serde_json::to_value(&report).expect("report");
    if let Some(rs) = rv["results"].as_array_mut() {
        for r in rs {
            if let Some(smt) = r["smt"].as_str().map(String::from) {
                r["smtRef"] = st
                    .cas_put(smt.as_bytes())
                    .await
                    .map(|d| json!(d))
                    .unwrap_or(Value::Null);
                r.as_object_mut().map(|o| o.remove("smt"));
            }
        }
    }
    Ok(
        json!({"verdict": report.verdict, "summary": report.summary, "report": rv, "repairs": contractlens_verify::repair::suggest(&report),
              "mappingVersions": irs.iter().map(|(_, v)| json!({"id": v["id"], "irDigest": v["irDigest"]})).collect::<Vec<_>>()}),
    )
}

/// A drift check queued by a webhook binding (CL-FR-36): compares the reported schema
/// revisions in the job's project and marks the proofs it affects stale.
async fn drift(st: &St, job: &Value) -> Result<Value, Value> {
    let input = |k: &str| job["input"][k].as_str().unwrap_or("").to_string();
    let doc = crate::api::run_drift_check(
        st,
        job["createdBy"].as_str().unwrap_or(""),
        job["projectId"].as_str().unwrap_or(""),
        &input("fromRevisionId"),
        &input("toRevisionId"),
    )
    .await
    .map_err(|p| failure(p.code, p.message))?;
    Ok(json!({
        "driftCheckId": doc["id"],
        "affectedMappingVersions": doc["affectedMappingVersions"].as_array().map_or(0, Vec::len),
    }))
}

async fn compile(st: &St, _id: &str, job: &Value) -> Result<Value, Value> {
    let vid = job["input"]["versionId"].clone();
    let (ir, v) = load_irs(st, &[vid]).await?.remove(0);
    // The proof the compile was gated on must still hold when the job runs.
    if let Some(vj) = job["input"]["verificationJobId"].as_str() {
        let proof = st
            .db
            .get("job", vj)
            .await
            .map_err(|e| failure("INTERNAL_ERROR", e))?
            .ok_or_else(|| failure("APPROVAL_REQUIRED", "the verification job disappeared"))?;
        if let Err(why) = crate::api::proof_gate(st, &proof) {
            return Err(failure(
                "APPROVAL_REQUIRED",
                format!("verification job {vj} no longer gates compilation: {why}"),
            ));
        }
    }
    let name = v["mappingName"].as_str().unwrap_or("mapping").to_string();
    let targets: Vec<String> = job["input"]["targets"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t.as_str().map(String::from))
                .collect()
        })
        .unwrap_or_default();
    let ir2 = ir.clone();
    let opts = contractlens_compile::ArtifactOptions {
        proof: match job["input"]["verificationJobId"].as_str() {
            Some(vj) => contractlens_compile::ProofStatus::verified(vj),
            None => contractlens_compile::ProofStatus::unverified(),
        },
        ..Default::default()
    };
    let compiled = tokio::task::spawn_blocking(move || {
        contractlens_engine::compile_artifacts(&ir2, &name, &opts)
    })
    .await
    .map_err(|e| json!({"code": "INTERNAL_ERROR", "message": e.to_string()}))?
    .map_err(engine_failure)?;
    // Self-test the compiled module against the reference interpreter before publishing.
    let ir3 = ir.clone();
    let test =
        tokio::task::spawn_blocking(move || contractlens_engine::run_tests(&ir3, &[], 200, &[]))
            .await
            .map_err(|e| json!({"code": "INTERNAL_ERROR", "message": e.to_string()}))?
            .map_err(engine_failure)?;
    if !test.differential_mismatches.is_empty() {
        return Err(
            json!({"code": "UNSUPPORTED", "message": "compiled artifact disagrees with the reference interpreter; nothing published", "mismatches": test.differential_mismatches}),
        );
    }
    let mut artifacts = vec![];
    for (path, bytes) in &compiled.files {
        let top = path.split('/').next().unwrap_or("");
        let t = match top {
            "wasm" => "wasm",
            "python" => "python",
            "ts" => "typescript",
            _ => "other",
        };
        if t != "other" && !targets.iter().any(|x| x == t) {
            continue;
        }
        let d = st
            .cas_put(bytes)
            .await
            .map_err(|p| json!({"code": p.code, "message": p.message}))?;
        crate::metrics::artifact_bytes(t, bytes.len());
        artifacts.push(json!({"path": path, "target": t, "sha256": d, "size": bytes.len()}));
    }
    Ok(
        json!({"artifacts": artifacts, "runtimeDigest": compiled.runtime_digest, "irDigest": ir.digest(), "differential": {"cases": test.differential_cases, "backend": test.backend},
              "diagnostics": [], "verificationJobId": job["input"]["verificationJobId"]}),
    )
}

/// Replay a stored bundle (signature, digests and every recorded obligation) in the worker,
/// never in the API process (CL-FR-38 "separated API/worker roles").
async fn bundle_replay(st: &St, job: &Value) -> Result<Value, Value> {
    let bid = job["input"]["bundleId"].as_str().unwrap_or("");
    let b = st
        .db
        .get("bundle", bid)
        .await
        .map_err(|e| failure("INTERNAL_ERROR", e))?
        .ok_or_else(|| failure("INVALID_INPUT", "the bundle disappeared"))?;
    if b["projectId"] != job["projectId"] {
        return Err(failure(
            "INVALID_INPUT",
            "the bundle belongs to another project",
        ));
    }
    let zip = st
        .cas_get(b["sha256"].as_str().unwrap_or(""))
        .await
        .map_err(|p| failure(p.code, p.message))?;
    let mut keys = vec![];
    for k in job["input"]["trustedKeys"].as_array().into_iter().flatten() {
        keys.push(
            contractlens_compile::bundle::verifying_key_from_hex(k.as_str().unwrap_or(""))
                .map_err(|e| failure("INVALID_INPUT", e))?,
        );
    }
    if let Some(k) = &st.signing_key {
        keys.push(k.verifying_key());
    }
    let require_sig = b["signed"] == json!(true);
    let solver = st.solver.clone();
    let r = tokio::task::spawn_blocking(move || {
        contractlens_engine::replay_bundle(&zip, &keys, require_sig, solver.as_ref())
    })
    .await
    .map_err(|e| failure("INTERNAL_ERROR", e))?;
    Ok(match r {
        Ok(r) => json!({"valid": true, "replay": r}),
        Err(e) => json!({"valid": false, "message": e.message}),
    })
}
