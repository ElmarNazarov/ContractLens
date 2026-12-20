//! Durable job worker: claims jobs with a lease, runs verification or compilation in a
//! blocking task (and webhook-queued drift checks), streams per-obligation progress events
//! and honours cancellation.
//! Jobs whose lease expires (worker crash) are reclaimed by any worker. Every write a worker
//! makes to a job is fenced by its lease: once another worker holds the job, the old one
//! stops and its results are dropped.
use crate::db::now_ms;
use crate::state::St;
use contractlens_core::ir::TransformIr;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

const LEASE_MS: u64 = 120_000;
const MAX_ATTEMPTS: u64 = 3;

pub fn spawn(st: St) {
    for n in 0..st.cfg.workers.max(1) {
        let st = st.clone();
        tokio::spawn(async move {
            let me = format!("{}-{n}", st.worker_id);
            loop {
                match st.db.claim_job(&me, LEASE_MS).await {
                    Ok(Some(job)) => run(&st, job).await,
                    Ok(None) => tokio::time::sleep(std::time::Duration::from_millis(250)).await,
                    Err(e) => {
                        eprintln!("worker {me}: {e}");
                        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    }
                }
            }
        });
    }
}

async fn event(st: &St, id: &str, v: Value) {
    if let Err(e) = st.db.append_event(id, v).await {
        eprintln!("event {id}: {e}");
    }
}

fn owned_by(j: &Value, owner: &str) -> bool {
    j["state"] == "running" && j["lease"]["owner"] == owner
}

/// Write the terminal state of a job this worker still holds the lease of, then append the
/// terminal event. Returns false (and writes nothing) when the lease was lost.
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
        .update("job", id, |j| {
            if !owned_by(j, owner) {
                return false;
            }
            j["state"] = json!(state);
            j["result"] = result;
            j["error"] = err;
            j["finishedAt"] = now_ms().into();
            j["lease"] = Value::Null;
            true
        })
        .await;
    match written {
        Ok(Some(_)) => {}
        Ok(None) => {
            eprintln!("job {id}: lease lost; result of {owner} dropped");
            return false;
        }
        Err(e) => {
            eprintln!("job {id}: {e}");
            return false;
        }
    }
    event(
        st,
        id,
        json!({"type": state, "at": now_ms(), "error": error}),
    )
    .await;
    true
}

fn failure(code: &str, message: impl std::fmt::Display) -> Value {
    json!({"code": code, "message": message.to_string()})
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

async fn run(st: &St, job: Value) {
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
        return;
    }
    if job["cancelRequested"] == json!(true) {
        finish(st, &id, &owner, "cancelled", Value::Null, Value::Null).await;
        return;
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
                        eprintln!("job {id}: heartbeat: {e}");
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
                if exp < now_ms() + LEASE_MS / 2 {
                    let renewed = st
                        .db
                        .update("job", &id, |j| {
                            if !owned_by(j, &owner) {
                                return false;
                            }
                            j["lease"]["expiresAt"] = (now_ms() + LEASE_MS).into();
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
                        Err(e) => eprintln!("job {id}: lease renewal: {e}"),
                    }
                }
            }
        })
    };

    let outcome = match job["kind"].as_str() {
        Some("verification") => verify(st, &id, &job, cancel.clone()).await,
        Some("compile") => compile(st, &id, &job).await,
        Some("drift") => drift(st, &job).await,
        _ => Err(json!({"code": "INTERNAL_ERROR", "message": "unknown job kind"})),
    };
    hb.abort();
    st.cancels.lock().await.remove(&id);
    if lost.load(Ordering::SeqCst) {
        eprintln!("job {id}: lease lost; result of {owner} dropped");
        return;
    }
    let cancelled = cancel.load(Ordering::SeqCst);
    match outcome {
        Ok(r) if cancelled => finish(st, &id, &owner, "cancelled", r, Value::Null).await,
        Ok(r) => finish(st, &id, &owner, "succeeded", r, Value::Null).await,
        Err(e) => finish(st, &id, &owner, "failed", Value::Null, e).await,
    };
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
    let task = tokio::task::spawn_blocking(move || {
        let mut v = contractlens_verify::Verifier::new(solver.as_ref());
        v.profile = profile;
        v.samples = samples;
        v.keep_smt = true;
        v.cancel = Some(cancel);
        let tx2 = tx.clone();
        v.on_result = Some(Box::new(move |n, total, r| {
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
    .map_err(|f| json!({"code": f.code, "message": f.message}))?;
    // Self-test the compiled module against the reference interpreter before publishing.
    let ir3 = ir.clone();
    let test =
        tokio::task::spawn_blocking(move || contractlens_engine::run_tests(&ir3, &[], 200, &[]))
            .await
            .map_err(|e| json!({"code": "INTERNAL_ERROR", "message": e.to_string()}))?
            .map_err(|f| json!({"code": f.code, "message": f.message}))?;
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
            .map_err(|p| json!({"code": p.code, "message": p.message}))?;
        artifacts.push(json!({"path": path, "target": t, "sha256": d, "size": bytes.len()}));
    }
    Ok(
        json!({"artifacts": artifacts, "runtimeDigest": compiled.runtime_digest, "irDigest": ir.digest(), "differential": {"cases": test.differential_cases, "backend": test.backend},
              "diagnostics": [], "verificationJobId": job["input"]["verificationJobId"]}),
    )
}
