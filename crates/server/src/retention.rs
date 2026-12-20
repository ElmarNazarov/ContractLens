//! Data retention, legal hold, delete/revoke cascades and housekeeping (§17.3, CL-FR-37,
//! CL-FR-38, CL-NFR-16).
//!
//! Classes and defaults (per project, configurable within server limits):
//! - `evidenceDays` (30): results of finished jobs (verification reports with witnesses and
//!   SMT query references, compile artifacts, drift results), bundles, drift checks and
//!   webhook delivery records. Expired jobs, bundles and drift checks stay as tombstones
//!   (identifiers, state, times); an expired verification result is also marked stale, so
//!   it can never open the compile or bundle gate again (re-verify instead).
//! - `rawDays` (7): raw uploaded material kept only as provenance: schema source texts. The
//!   imported schema IR that mappings use is not raw material and stays.
//! - `auditDays` (90, never less than 90): audit records. Each expiry run is itself audited.
//!
//! Never expired by retention: projects, schemas and their IR, mappings, mapping revisions,
//! approved mapping versions and their revocations, compositions and webhook bindings.
//! Approvals end only through revocation. A legal hold (Owner only, audited) stops both the
//! expiry run and every deletion in its project.
//!
//! Deletion (`DELETE` of a project, schema or bundle) removes documents, event logs,
//! outbox entries and idempotency records at once; CAS objects that are no longer
//! referenced are collected by the next reaper run after the CAS grace period, and backups
//! drop them when they rotate out. Audit records outlive the data they describe for the
//! audit retention period.
use crate::api::{body, load, who};
use crate::auth::{Perm, Principal, Role, require};
use crate::db::now_ms;
use crate::problem::{ApiResult, Problem};
use crate::state::St;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// Audit records are kept at least this long whatever a project or operator configures.
pub const AUDIT_FLOOR_DAYS: u32 = 90;
/// Pseudo-project of instance-wide audit records (CAS collection runs).
pub const INSTANCE: &str = "_instance";

/// Retention periods of one project, in days.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetentionPolicy {
    pub evidence_days: u32,
    pub raw_days: u32,
    pub audit_days: u32,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        RetentionPolicy {
            evidence_days: 30,
            raw_days: 7,
            audit_days: 90,
        }
    }
}

fn min_policy() -> RetentionPolicy {
    RetentionPolicy {
        evidence_days: 1,
        raw_days: 0,
        audit_days: AUDIT_FLOOR_DAYS,
    }
}
fn max_policy() -> RetentionPolicy {
    RetentionPolicy {
        evidence_days: 3650,
        raw_days: 30,
        audit_days: 3650,
    }
}
fn hour() -> u64 {
    3600
}
fn d7() -> u32 {
    7
}
fn d90() -> u32 {
    90
}

/// Server retention settings (`retention` in the configuration).
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RetentionConfig {
    /// Retention a new project starts with (copied into its policy, version 1).
    #[serde(default)]
    pub defaults: RetentionPolicy,
    /// Lower and upper bounds a project may choose (the audit floor is 90 days).
    #[serde(default = "min_policy")]
    pub min: RetentionPolicy,
    #[serde(default = "max_policy")]
    pub max: RetentionPolicy,
    /// Seconds between maintenance runs (retention expiry and reaper) in the worker role;
    /// 0 turns the schedule off (`POST /v1/maintenance/run` still works).
    #[serde(default = "hour")]
    pub interval_secs: u64,
    /// CAS objects written within this many seconds are never collected (at least 600).
    #[serde(default = "hour")]
    pub cas_grace_secs: u64,
    /// Temporary files of interrupted writes older than this are removed (at least 600).
    #[serde(default = "hour")]
    pub tmp_grace_secs: u64,
    /// Idempotency records are forgotten after this many days (at least 1).
    #[serde(default = "d7")]
    pub idempotency_days: u32,
    /// Webhook delivery and signature records are kept this many days (at least 1, far
    /// beyond the 5-minute signature window; GitHub-style signatures carry no timestamp,
    /// so a delivery could be replayed once its record is gone).
    #[serde(default = "d90")]
    pub delivery_days: u32,
    /// Undelivered outbox entries are dropped after this many days (delivered ones after 1).
    #[serde(default = "d7")]
    pub outbox_days: u32,
}

impl Default for RetentionConfig {
    fn default() -> Self {
        serde_json::from_value(json!({})).expect("defaults")
    }
}

impl RetentionConfig {
    pub fn validate(&self) -> Result<(), String> {
        let (lo, d, hi) = (&self.min, &self.defaults, &self.max);
        for (name, l, v, h) in [
            (
                "evidenceDays",
                lo.evidence_days,
                d.evidence_days,
                hi.evidence_days,
            ),
            ("rawDays", lo.raw_days, d.raw_days, hi.raw_days),
            ("auditDays", lo.audit_days, d.audit_days, hi.audit_days),
        ] {
            if !(l <= v && v <= h) {
                return Err(format!(
                    "retention: {name} needs min <= defaults <= max (got {l} <= {v} <= {h})"
                ));
            }
        }
        if lo.evidence_days == 0 {
            return Err("retention: min.evidenceDays must be at least 1".into());
        }
        if lo.audit_days < AUDIT_FLOOR_DAYS {
            return Err(format!(
                "retention: audit records are kept at least {AUDIT_FLOOR_DAYS} days"
            ));
        }
        if self.cas_grace_secs < 600 || self.tmp_grace_secs < 600 {
            return Err("retention: casGraceSecs and tmpGraceSecs must be at least 600".into());
        }
        if self.idempotency_days == 0 || self.delivery_days == 0 || self.outbox_days == 0 {
            return Err(
                "retention: idempotencyDays, deliveryDays and outboxDays must be at least 1".into(),
            );
        }
        Ok(())
    }

    /// Check periods a project asks for against the limits of this server.
    pub fn check(&self, p: &RetentionPolicy) -> Result<(), String> {
        for (name, v, lo, hi) in [
            (
                "evidenceDays",
                p.evidence_days,
                self.min.evidence_days,
                self.max.evidence_days,
            ),
            ("rawDays", p.raw_days, self.min.raw_days, self.max.raw_days),
            (
                "auditDays",
                p.audit_days,
                self.min.audit_days.max(AUDIT_FLOOR_DAYS),
                self.max.audit_days,
            ),
        ] {
            if v < lo || v > hi {
                return Err(format!(
                    "retention: {name} must be between {lo} and {hi} days on this server"
                ));
            }
        }
        Ok(())
    }

    /// The periods in force: those of the project's policy (`policy.retention`) clamped to
    /// the current limits, or the server defaults where there is no project (instance-wide
    /// records, audit records of deleted projects).
    pub fn effective(&self, project: Option<&Value>) -> RetentionPolicy {
        let own = project.map_or(self.defaults, crate::api_policy::retention_of);
        RetentionPolicy {
            evidence_days: own
                .evidence_days
                .clamp(self.min.evidence_days, self.max.evidence_days),
            raw_days: own.raw_days.clamp(self.min.raw_days, self.max.raw_days),
            audit_days: own.audit_days.clamp(
                self.min.audit_days.max(AUDIT_FLOOR_DAYS),
                self.max.audit_days,
            ),
        }
    }
}

pub fn on_hold(project: &Value) -> bool {
    project.get("legalHold").is_some_and(|h| h.is_object())
}

fn system() -> Principal {
    Principal {
        id: "system:retention".into(),
        local: false,
        operator: false,
    }
}

// ------------------------------------------------------------------ expiry

/// What an expiry run removed (or, in a dry run, would remove).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Expired {
    pub jobs: usize,
    pub bundles: usize,
    pub drift_checks: usize,
    pub webhook_events: usize,
    pub schema_texts: usize,
    pub audit_events: usize,
}

impl Expired {
    fn total(&self) -> usize {
        self.jobs
            + self.bundles
            + self.drift_checks
            + self.webhook_events
            + self.schema_texts
            + self.audit_events
    }
    fn add(&mut self, o: &Expired) {
        self.jobs += o.jobs;
        self.bundles += o.bundles;
        self.drift_checks += o.drift_checks;
        self.webhook_events += o.webhook_events;
        self.schema_texts += o.schema_texts;
        self.audit_events += o.audit_events;
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SweepReport {
    pub projects: usize,
    /// Projects skipped because of a legal hold.
    pub held: usize,
    pub expired: Expired,
}

async fn all_of(st: &St, kind: &str, project: Option<&str>) -> Result<Vec<Value>, String> {
    let mut out = vec![];
    let mut after: Option<String> = None;
    loop {
        let page = st.db.list(kind, project, after.as_deref(), 500).await?;
        let n = page.len();
        after = page.last().and_then(|v| v["id"].as_str()).map(String::from);
        out.extend(page);
        if n < 500 {
            return Ok(out);
        }
    }
}

fn purged(v: &Value) -> bool {
    v.get("purgedAt").is_some_and(|x| !x.is_null())
}

fn older(v: &Value, keys: &[&str], cutoff: u64) -> bool {
    keys.iter()
        .find_map(|k| v[*k].as_u64())
        .is_some_and(|t| t < cutoff)
}

const TERMINAL: [&str; 3] = ["succeeded", "failed", "cancelled"];

/// Expire everything older than its retention period in every project not under legal
/// hold, as of `now` (milliseconds; injectable for tests). A dry run only counts.
pub async fn sweep(st: &St, now: u64, dry_run: bool) -> Result<SweepReport, String> {
    let cfg = &st.cfg.retention;
    let mut rep = SweepReport::default();
    let projects = all_of(st, "project", None).await?;
    let by_id: BTreeMap<String, &Value> = projects
        .iter()
        .filter_map(|p| p["id"].as_str().map(|id| (id.to_string(), p)))
        .collect();
    for p in &projects {
        let pid = p["id"].as_str().unwrap_or("");
        rep.projects += 1;
        if on_hold(p) {
            rep.held += 1;
            continue;
        }
        let pol = cfg.effective(Some(p));
        let ex = sweep_project(st, pid, pol, now, dry_run).await?;
        if ex.total() > 0 && !dry_run {
            st.audit(
                pid,
                &system(),
                "retention.expire",
                pid,
                json!({"expired": ex, "policy": pol, "asOf": now}),
            )
            .await
            .map_err(|e| e.message)?;
        }
        rep.expired.add(&ex);
    }
    // Instance-wide webhook deliveries (no project) follow the server default.
    let pol = cfg.effective(None);
    let mut inst = Expired::default();
    for e in all_of(st, "webhook_event", Some("_webhooks")).await? {
        if older(
            &e,
            &["receivedAt"],
            now.saturating_sub(pol.evidence_days as u64 * DAY_MS),
        ) {
            inst.webhook_events += 1;
            if !dry_run {
                st.db
                    .delete("webhook_event", e["id"].as_str().unwrap_or(""))
                    .await?;
            }
        }
    }
    // Audit records of every project, including deleted projects and instance records.
    let mut audit_by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for a in all_of(st, "audit", None).await? {
        let pid = a["projectId"].as_str().unwrap_or("").to_string();
        let proj = by_id.get(&pid).copied();
        if proj.is_some_and(on_hold) {
            continue;
        }
        let days = cfg.effective(proj).audit_days as u64;
        if older(&a, &["at"], now.saturating_sub(days * DAY_MS)) {
            audit_by
                .entry(pid)
                .or_default()
                .push(a["id"].as_str().unwrap_or("").to_string());
        }
    }
    for (pid, ids) in &audit_by {
        inst.audit_events += ids.len();
        if dry_run {
            continue;
        }
        for id in ids {
            st.db.delete("audit", id).await?;
        }
        if by_id.contains_key(pid) {
            st.audit(
                pid,
                &system(),
                "retention.expire",
                pid,
                json!({"expired": {"auditEvents": ids.len()}, "asOf": now}),
            )
            .await
            .map_err(|e| e.message)?;
        }
    }
    rep.expired.add(&inst);
    Ok(rep)
}

async fn sweep_project(
    st: &St,
    pid: &str,
    pol: RetentionPolicy,
    now: u64,
    dry_run: bool,
) -> Result<Expired, String> {
    let mut ex = Expired::default();
    let evidence = now.saturating_sub(pol.evidence_days as u64 * DAY_MS);
    let raw = now.saturating_sub(pol.raw_days as u64 * DAY_MS);
    for j in all_of(st, "job", Some(pid)).await? {
        if purged(&j)
            || !TERMINAL.contains(&j["state"].as_str().unwrap_or(""))
            || !older(&j, &["finishedAt", "createdAt"], evidence)
        {
            continue;
        }
        ex.jobs += 1;
        if dry_run {
            continue;
        }
        let id = j["id"].as_str().unwrap_or("").to_string();
        st.db
            .update("job", &id, |j| {
                if purged(j) || !TERMINAL.contains(&j["state"].as_str().unwrap_or("")) {
                    return false;
                }
                tombstone_job(j, now, "expired by the project retention policy");
                true
            })
            .await?;
        st.db.delete_events(&id).await?;
    }
    for b in all_of(st, "bundle", Some(pid)).await? {
        if purged(&b) || !older(&b, &["createdAt"], evidence) {
            continue;
        }
        ex.bundles += 1;
        if !dry_run {
            st.db
                .update("bundle", b["id"].as_str().unwrap_or(""), |b| {
                    if purged(b) {
                        return false;
                    }
                    strip(b, &["sha256", "size", "manifest"]);
                    mark(b, now, "expired by the project retention policy");
                    true
                })
                .await?;
        }
    }
    for d in all_of(st, "drift_check", Some(pid)).await? {
        if purged(&d) || !older(&d, &["createdAt"], evidence) {
            continue;
        }
        ex.drift_checks += 1;
        if !dry_run {
            st.db
                .update("drift_check", d["id"].as_str().unwrap_or(""), |d| {
                    if purged(d) {
                        return false;
                    }
                    strip(d, &["diff", "affectedMappingVersions"]);
                    mark(d, now, "expired by the project retention policy");
                    true
                })
                .await?;
        }
    }
    for e in all_of(st, "webhook_event", Some(pid)).await? {
        if older(&e, &["receivedAt"], evidence) {
            ex.webhook_events += 1;
            if !dry_run {
                st.db
                    .delete("webhook_event", e["id"].as_str().unwrap_or(""))
                    .await?;
            }
        }
    }
    for r in all_of(st, "schema_revision", Some(pid)).await? {
        if r["textRef"].is_null() || !older(&r, &["createdAt"], raw) {
            continue;
        }
        ex.schema_texts += 1;
        if !dry_run {
            let bytes = text_bytes(st, &r).await;
            let done = st
                .db
                .update("schema_revision", r["id"].as_str().unwrap_or(""), |r| {
                    if r["textRef"].is_null() {
                        return false;
                    }
                    r["textRef"] = Value::Null;
                    r["textPurgedAt"] = now.into();
                    true
                })
                .await?;
            if done.is_some() {
                release(st, pid, bytes).await?;
            }
        }
    }
    Ok(ex)
}

fn strip(v: &mut Value, keys: &[&str]) {
    if let Some(o) = v.as_object_mut() {
        for k in keys {
            o.remove(*k);
        }
    }
}

fn mark(v: &mut Value, now: u64, reason: &str) {
    v["purgedAt"] = now.into();
    v["purgeReason"] = json!(reason);
}

/// Turn a finished job into a tombstone: identifiers, state and times stay; inputs that
/// identify what was run stay; results, errors and leases go. The result is also marked
/// stale so no gate accepts it again: proof_gate needs `result.verdict == "verified"` and
/// no stale mark, and both now fail (fail closed; verify the mapping version again).
pub fn tombstone_job(j: &mut Value, now: u64, reason: &str) {
    let verdict = j["result"]["verdict"].clone();
    strip(j, &["result", "error", "lease"]);
    j["result"] = Value::Null;
    j["error"] = Value::Null;
    j["purgedVerdict"] = verdict;
    mark(j, now, reason);
    if j.get("staleAt").is_none_or(|x| x.is_null()) {
        j["staleAt"] = now.into();
    }
    j["staleReason"] = json!(format!("{reason}: the result was purged; verify again"));
}

// ------------------------------------------------------------------ reaper

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReapReport {
    /// Unreferenced CAS objects older than the grace period (deleted unless dry run).
    pub cas_objects: usize,
    pub cas_bytes: u64,
    pub tmp_files: usize,
    pub pins: usize,
    pub idempotency: usize,
    pub deliveries: usize,
    pub outbox_delivered: usize,
    pub outbox_undelivered: usize,
    pub orphan_events: usize,
    /// A backup was copying the CAS: no object was deleted in this run.
    pub cas_paused: bool,
}

/// Marker a backup holds in a filesystem CAS while it copies it (`scripts/backup.sh`).
pub const BACKUP_MARKER: &str = ".backup-running";

/// Whether a backup is copying the CAS now (a marker younger than six hours, by the wall
/// clock). Deleting objects meanwhile could drop one that the metadata dump, taken just
/// before, still references.
pub fn backup_running(st: &St) -> bool {
    let Some(dir) = st.cas.dir() else {
        return false;
    };
    std::fs::metadata(dir.join(BACKUP_MARKER))
        .and_then(|m| m.modified())
        .is_ok_and(|t| t.elapsed().map_or(true, |e| e.as_secs() < 6 * 3600))
}

/// Collect unreferenced CAS objects and expired housekeeping records as of `now`.
pub async fn reap(st: &St, now: u64, dry_run: bool) -> Result<ReapReport, String> {
    let cfg = &st.cfg.retention;
    let mut rep = ReapReport::default();
    let cas_cutoff = now.saturating_sub(cfg.cas_grace_secs * 1000);
    let tmp_cutoff = now.saturating_sub(cfg.tmp_grace_secs * 1000);
    rep.cas_paused = backup_running(st);
    let (n, bytes) = reap_cas(st, cas_cutoff, dry_run).await?;
    rep.cas_objects = n;
    rep.cas_bytes = bytes;
    // Pins of objects the store does not hold (writes that failed after pinning).
    let stored: BTreeSet<String> = st.cas.list().await?.into_iter().map(|o| o.digest).collect();
    let dangling: Vec<String> = st
        .db
        .cas_pins()
        .await?
        .into_iter()
        .filter(|(d, t)| !stored.contains(d) && *t < cas_cutoff)
        .map(|(d, _)| d)
        .collect();
    if dry_run {
        rep.pins = dangling.len();
        return Ok(rep);
    }
    rep.pins = st.db.cas_unpin_stale(&dangling, cas_cutoff).await?;
    rep.tmp_files = st.cas.sweep_tmp(tmp_cutoff).await?;
    if let Some(root) = st.db.file_root() {
        rep.tmp_files += crate::cas::sweep_tmp_dir(&root, tmp_cutoff)?;
        if let Ok(rd) = std::fs::read_dir(root.join("objects")) {
            for k in rd.flatten() {
                rep.tmp_files += crate::cas::sweep_tmp_dir(&k.path(), tmp_cutoff)?;
            }
        }
    }
    rep.idempotency = st
        .db
        .expire_idempotency(now.saturating_sub(cfg.idempotency_days as u64 * DAY_MS))
        .await?;
    rep.deliveries = st
        .db
        .expire_deliveries(now.saturating_sub(cfg.delivery_days as u64 * DAY_MS))
        .await?;
    let (d, u) = st
        .db
        .expire_outbox(
            now.saturating_sub(DAY_MS),
            now.saturating_sub(cfg.outbox_days as u64 * DAY_MS),
        )
        .await?;
    rep.outbox_delivered = d;
    rep.outbox_undelivered = u;
    rep.orphan_events = st
        .db
        .delete_orphan_events(now.saturating_sub(DAY_MS))
        .await?;
    Ok(rep)
}

/// Mark and sweep the CAS: an object is deleted only when no live document references it
/// and it was not written since `cutoff`. Race-safe against concurrent writes of the same
/// digest: the in-process lock excludes writers of this process, and the digest's pin row
/// (locked in `cas_reap_begin`) makes writers of other processes wait; a writer pins
/// before it checks or writes the object, so it either sees a fresh pin (the collector
/// skips the object) or re-creates the object after the collector deleted it.
pub async fn reap_cas(st: &St, cutoff: u64, dry_run: bool) -> Result<(usize, u64), String> {
    if backup_running(st) {
        return Ok((0, 0));
    }
    let live = st.db.live_cas_refs().await?;
    let pins: BTreeMap<String, u64> = if dry_run {
        st.db.cas_pins().await?.into_iter().collect()
    } else {
        BTreeMap::new()
    };
    let (mut n, mut bytes) = (0usize, 0u64);
    for o in st.cas.list().await? {
        if live.contains(&o.digest) {
            continue;
        }
        if dry_run {
            let pinned = pins.get(&o.digest).copied().unwrap_or(o.modified_ms);
            if pinned < cutoff {
                n += 1;
                bytes += o.size;
            }
            continue;
        }
        let _w = st.cas_lock.write().await;
        let Some(lock) = st
            .db
            .cas_reap_begin(&o.digest, cutoff, o.modified_ms)
            .await?
        else {
            continue;
        };
        st.cas.delete(&o.digest).await?;
        lock.commit(&st.db).await?;
        n += 1;
        bytes += o.size;
    }
    if n > 0 && !dry_run {
        st.audit(
            INSTANCE,
            &system(),
            "cas.collect",
            INSTANCE,
            json!({"objects": n, "bytes": bytes}),
        )
        .await
        .map_err(|e| e.message)?;
    }
    Ok((n, bytes))
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MaintenanceReport {
    pub dry_run: bool,
    /// Another process held the maintenance lock: nothing was done.
    pub skipped: bool,
    pub sweep: SweepReport,
    pub reap: ReapReport,
}

/// One maintenance run (expiry, then collection) under the maintenance lock.
pub async fn run(st: &St, now: u64, dry_run: bool) -> Result<MaintenanceReport, String> {
    let Some(lock) = st.db.try_maintenance_lock().await? else {
        return Ok(MaintenanceReport {
            dry_run,
            skipped: true,
            ..Default::default()
        });
    };
    let res = async {
        let sweep = sweep(st, now, dry_run).await?;
        if !dry_run {
            let e = &sweep.expired;
            let evidence = e.jobs + e.bundles + e.drift_checks + e.webhook_events;
            for (class, n) in [
                ("evidence", evidence),
                ("raw", e.schema_texts),
                ("audit", e.audit_events),
            ] {
                if n > 0 {
                    crate::metrics::retention_purged(class, n as u64);
                }
            }
        }
        let reap = reap(st, now, dry_run).await?;
        if !dry_run && reap.cas_objects > 0 {
            crate::metrics::retention_purged("cas", reap.cas_objects as u64);
        }
        Ok::<_, String>(MaintenanceReport {
            dry_run,
            skipped: false,
            sweep,
            reap,
        })
    }
    .await;
    lock.release().await;
    res
}

/// The scheduled maintenance task of the worker role (first run after at most five
/// minutes, then every `retention.intervalSecs`; None when the schedule is off). It starts
/// no run once the process drains. Logs counts only.
pub fn spawn(st: St) -> Option<tokio::task::JoinHandle<()>> {
    let every = st.cfg.retention.interval_secs;
    if every == 0 {
        return None;
    }
    Some(tokio::spawn(async move {
        let mut wait = every.min(300);
        loop {
            tokio::select! {
                _ = st.lifecycle.drained() => return,
                _ = tokio::time::sleep(std::time::Duration::from_secs(wait)) => {}
            }
            wait = every;
            match run(&st, now_ms(), false).await {
                Ok(r) if r.skipped => {}
                Ok(r) => {
                    let counts =
                        json!({"expired": r.sweep.expired, "held": r.sweep.held, "reaped": r.reap});
                    tracing::info!(%counts, "maintenance run finished");
                }
                Err(e) => {
                    tracing::error!(error = %crate::telemetry::redact(&e), "maintenance run failed")
                }
            }
        }
    }))
}

// ------------------------------------------------------------------ deletion cascades

/// Size of the source text a schema revision still holds (0 once it expired).
async fn text_bytes(st: &St, rev: &Value) -> u64 {
    match rev["textRef"].as_str() {
        Some(d) => st.cas_get(d).await.map_or(0, |b| b.len() as u64),
        None => 0,
    }
}

/// What a revision counts against the storage quota of its project: the same sizes
/// `quota::reserve_storage` was charged with when the revision was stored.
async fn charged_bytes(st: &St, kind: &str, id: &str) -> Result<u64, String> {
    if kind != "schema_revision" && kind != "mapping_revision" {
        return Ok(0);
    }
    let Some(v) = st.db.get(kind, id).await? else {
        return Ok(0);
    };
    let len = |v: &Value| serde_json::to_vec(v).map_or(0, |b| b.len() as u64);
    Ok(if kind == "schema_revision" {
        text_bytes(st, &v).await + len(&v["ir"])
    } else {
        len(&v)
    })
}

async fn release(st: &St, pid: &str, bytes: u64) -> Result<(), String> {
    if bytes == 0 {
        return Ok(());
    }
    crate::quota::release_storage(st, pid, bytes)
        .await
        .map_err(|e| e.message)
}

/// Delete documents (and the event logs and idempotency records of the deleted ones).
/// `quota_of` names the remaining project whose storage quota gets the space back (None
/// when the project itself is deleted, its quota record included).
async fn delete_docs(
    st: &St,
    docs: &[(String, String)],
    quota_of: Option<&str>,
) -> Result<BTreeMap<String, usize>, String> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut ids = vec![];
    for (kind, id) in docs {
        let charged = match quota_of {
            Some(_) => charged_bytes(st, kind, id).await?,
            None => 0,
        };
        if kind == "job" {
            st.db.delete_events(id).await?;
        }
        if st.db.delete(kind, id).await? {
            *counts.entry(kind.clone()).or_default() += 1;
            ids.push(id.clone());
            if let Some(pid) = quota_of {
                release(st, pid, charged).await?;
            }
        }
    }
    st.db.delete_idempotency_refs(&ids).await?;
    Ok(counts)
}

/// Every document of a project except its audit records.
async fn project_docs(st: &St, pid: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = vec![];
    for kind in st.db.kinds().await? {
        if kind == "audit" {
            continue;
        }
        for v in all_of(st, &kind, Some(pid)).await? {
            if let Some(id) = v["id"].as_str() {
                out.push((kind.clone(), id.to_string()));
            }
        }
    }
    Ok(out)
}

/// Documents derived from a schema: its revisions and their annotation sets, the mapping
/// revisions and versions built on them with their approval requests, jobs over those
/// versions, revisions or bundles, bundles, compositions and drift checks. Mappings left
/// without revisions are included.
async fn schema_dependents(
    st: &St,
    pid: &str,
    schema_id: &str,
) -> Result<(Vec<(String, String)>, Vec<Value>), String> {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let revs: BTreeSet<String> = all_of(st, "schema_revision", Some(pid))
        .await?
        .iter()
        .filter(|r| r["schemaId"] == json!(schema_id))
        .map(|r| s(r, "id"))
        .collect();
    let uses = |v: &Value| {
        revs.contains(&s(v, "sourceSchemaRevisionId"))
            || revs.contains(&s(v, "targetSchemaRevisionId"))
    };
    let mrevs_all = all_of(st, "mapping_revision", Some(pid)).await?;
    let mrevs: BTreeSet<String> = mrevs_all
        .iter()
        .filter(|r| uses(r))
        .map(|r| s(r, "id"))
        .collect();
    let mvers: BTreeSet<String> = all_of(st, "mapping_version", Some(pid))
        .await?
        .iter()
        .filter(|v| uses(v) || mrevs.contains(&s(v, "revisionId")))
        .map(|v| s(v, "id"))
        .collect();
    let all_jobs = all_of(st, "job", Some(pid)).await?;
    let mut jobs: BTreeSet<String> = all_jobs
        .iter()
        .filter(|j| {
            let i = &j["input"];
            mvers.contains(&s(i, "versionId"))
                || i["versionIds"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|x| x.as_str().is_some_and(|x| mvers.contains(x)))
                })
                || revs.contains(&s(i, "fromRevisionId"))
                || revs.contains(&s(i, "toRevisionId"))
        })
        .map(|j| s(j, "id"))
        .collect();
    let mut out: Vec<(String, String)> = vec![];
    let bundles: BTreeSet<String> = all_of(st, "bundle", Some(pid))
        .await?
        .iter()
        .filter(|b| {
            mvers.contains(&s(b, "mappingVersionId")) || jobs.contains(&s(b, "verificationJobId"))
        })
        .map(|b| s(b, "id"))
        .collect();
    out.extend(bundles.iter().map(|id| ("bundle".to_string(), id.clone())));
    // Replay jobs of those bundles.
    jobs.extend(
        all_jobs
            .iter()
            .filter(|j| bundles.contains(&s(&j["input"], "bundleId")))
            .map(|j| s(j, "id")),
    );
    for a in all_of(st, "annset", Some(pid)).await? {
        if revs.contains(&s(&a, "schemaRevisionId")) {
            out.push(("annset".into(), s(&a, "id")));
        }
    }
    for a in all_of(st, "apreq", Some(pid)).await? {
        let target = s(&a, "targetId");
        if mvers.contains(&target) || mrevs.contains(&target) {
            out.push(("apreq".into(), s(&a, "id")));
        }
    }
    for c in all_of(st, "composition", Some(pid)).await? {
        let staged = c["stages"].as_array().is_some_and(|a| {
            a.iter()
                .any(|x| x.as_str().is_some_and(|x| mvers.contains(x)))
        });
        if staged || jobs.contains(&s(&c, "verificationJobId")) {
            out.push(("composition".into(), s(&c, "id")));
        }
    }
    for d in all_of(st, "drift_check", Some(pid)).await? {
        if revs.contains(&s(&d, "fromRevisionId")) || revs.contains(&s(&d, "toRevisionId")) {
            out.push(("drift_check".into(), s(&d, "id")));
        }
    }
    out.extend(jobs.iter().map(|id| ("job".to_string(), id.clone())));
    out.extend(
        mvers
            .iter()
            .map(|id| ("mapping_version".to_string(), id.clone())),
    );
    out.extend(
        mrevs
            .iter()
            .map(|id| ("mapping_revision".to_string(), id.clone())),
    );
    // Mappings: deleted when no revision remains, otherwise re-pointed at their latest
    // remaining revision.
    let mut repoint = vec![];
    for m in all_of(st, "mapping", Some(pid)).await? {
        let mid = s(&m, "id");
        let mine: Vec<&Value> = mrevs_all
            .iter()
            .filter(|r| r["mappingId"] == json!(mid))
            .collect();
        if mine.is_empty() || mine.iter().all(|r| mrevs.contains(&s(r, "id"))) {
            if mine.iter().any(|r| mrevs.contains(&s(r, "id"))) {
                out.push(("mapping".into(), mid));
            }
        } else if mrevs.contains(&s(&m, "latestRevisionId")) {
            let last = mine
                .iter()
                .filter(|r| !mrevs.contains(&s(r, "id")))
                .max_by_key(|r| r["revision"].as_u64().unwrap_or(0))
                .expect("a remaining revision");
            let mut m2 = m.clone();
            m2["latestRevision"] = last["revision"].clone();
            m2["latestRevisionId"] = last["id"].clone();
            repoint.push(m2);
        }
    }
    out.extend(
        revs.iter()
            .map(|id| ("schema_revision".to_string(), id.clone())),
    );
    Ok((out, repoint))
}

// ------------------------------------------------------------------ handlers

fn owner_only(proj: &Value, p: &Principal, what: &str) -> ApiResult<()> {
    if require(proj, p, Perm::Manage)? != Role::Owner {
        return Err(Problem::denied(format!("only an Owner may {what}")));
    }
    Ok(())
}

fn not_held(proj: &Value) -> ApiResult<()> {
    if on_hold(proj) {
        return Err(Problem::conflict(
            "the project is under legal hold: nothing in it can be deleted until an Owner releases the hold",
        ));
    }
    Ok(())
}

fn retention_view(st: &St, proj: &Value) -> Value {
    let cfg = &st.cfg.retention;
    json!({
        "projectId": proj["id"], "policy": cfg.effective(Some(proj)), "configured": crate::api_policy::retention_of(proj),
        "defaults": cfg.defaults, "min": cfg.min, "max": cfg.max,
        "legalHold": proj.get("legalHold").cloned().unwrap_or(Value::Null),
    })
}

/// The retention policy in force for a project, the server defaults and limits, and the
/// legal hold.
pub async fn get_retention(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let proj = load(&st, "project", &id).await?;
    require(&proj, &p, Perm::Read)?;
    Ok(Json(retention_view(&st, &proj)))
}

/// Set a project's retention periods (Owner or Admin), within the server's limits.
pub async fn set_retention(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let proj = load(&st, "project", &id).await?;
    require(&proj, &p, Perm::Manage)?;
    let b: RetentionPolicy = body(&raw)?;
    st.cfg.retention.check(&b).map_err(Problem::invalid)?;
    // The periods are part of the project policy: versioned, hashed and audited with it.
    let mut changes = serde_json::Map::new();
    changes.insert("retention".into(), json!(b));
    let updated =
        crate::api_policy::change_policy(&st, &p, proj, changes, "project.retention").await?;
    Ok(Json(retention_view(&st, &updated)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LegalHoldReq {
    /// true places the project under legal hold, false releases it.
    hold: bool,
    /// Why (recorded in the audit trail).
    reason: String,
}

/// Place or release a legal hold (Owner only, audited). While held, retention expiry
/// skips the project and nothing in it can be deleted.
pub async fn set_legal_hold(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let proj = load(&st, "project", &id).await?;
    owner_only(&proj, &p, "place or release a legal hold")?;
    let b: LegalHoldReq = body(&raw)?;
    if b.reason.trim().is_empty() || b.reason.len() > 500 {
        return Err(Problem::invalid(
            "a legal hold needs a reason of 1..500 characters",
        ));
    }
    if b.hold == on_hold(&proj) {
        return Ok(Json(retention_view(&st, &proj)));
    }
    let now = now_ms();
    let who_id = p.id.clone();
    let reason = b.reason.clone();
    let updated = st
        .db
        .update("project", &id, |v| {
            if b.hold {
                v["legalHold"] = json!({"setBy": who_id, "setAt": now, "reason": reason});
            } else if let Some(o) = v.as_object_mut() {
                o.remove("legalHold");
            }
            true
        })
        .await
        .map_err(Problem::internal)?
        .ok_or_else(Problem::not_found)?;
    let action = if b.hold {
        "project.legal_hold.set"
    } else {
        "project.legal_hold.release"
    };
    st.audit(&id, &p, action, &id, json!({"reason": b.reason}))
        .await?;
    Ok(Json(retention_view(&st, &updated)))
}

/// Delete a project and everything in it (Owner only; refused under legal hold). Its
/// audit trail is kept for the audit retention period.
pub async fn delete_project(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let proj = load(&st, "project", &id).await?;
    owner_only(&proj, &p, "delete a project")?;
    not_held(&proj)?;
    let mut docs = project_docs(&st, &id).await.map_err(Problem::internal)?;
    // The project document last: a failure part-way leaves a project that can be deleted again.
    docs.retain(|(k, _)| k != "project");
    let mut counts = delete_docs(&st, &docs, None)
        .await
        .map_err(Problem::internal)?;
    counts.extend(
        delete_docs(&st, &[("project".to_string(), id.clone())], None)
            .await
            .map_err(Problem::internal)?,
    );
    st.audit(&id, &p, "project.delete", &id, json!({"deleted": counts}))
        .await?;
    Ok(Json(
        json!({"id": id, "deleted": counts, "casObjects": "collected by the next reaper run once unreferenced"}),
    ))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CascadeQuery {
    /// Also delete the annotation sets, mapping revisions, approved versions, approval
    /// requests, jobs, bundles, compositions and drift checks built on the schema (refused
    /// without it when there are any).
    #[serde(default)]
    cascade: Option<bool>,
}

/// Delete a schema with its revisions (Owner or Admin; refused under legal hold). Mapping
/// revisions and approved versions built on it, their jobs, bundles, compositions and drift
/// checks go too, but only with `?cascade=true`.
pub async fn delete_schema(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(c): Query<CascadeQuery>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let s = load(&st, "schema", &id).await?;
    let pid = s["projectId"].as_str().unwrap_or("").to_string();
    let proj = load(&st, "project", &pid).await?;
    require(&proj, &p, Perm::Manage)?;
    not_held(&proj)?;
    let (mut docs, repoint) = schema_dependents(&st, &pid, &id)
        .await
        .map_err(Problem::internal)?;
    let derived = docs.iter().filter(|(k, _)| k != "schema_revision").count();
    if derived > 0 && c.cascade != Some(true) {
        let mut by: BTreeMap<&str, usize> = BTreeMap::new();
        for (k, _) in docs.iter().filter(|(k, _)| k != "schema_revision") {
            *by.entry(k.as_str()).or_default() += 1;
        }
        return Err(Problem::conflict(format!(
            "the schema is used by {derived} derived objects ({}); repeat with ?cascade=true to delete them too",
            by.iter()
                .map(|(k, n)| format!("{n} {k}"))
                .collect::<Vec<_>>()
                .join(", ")
        )));
    }
    docs.push(("schema".into(), id.clone()));
    for m in &repoint {
        st.db
            .put("mapping", m["id"].as_str().unwrap_or(""), &pid, m)
            .await
            .map_err(Problem::internal)?;
    }
    let counts = delete_docs(&st, &docs, Some(&pid))
        .await
        .map_err(Problem::internal)?;
    st.audit(
        &pid,
        &p,
        "schema.delete",
        &id,
        json!({"deleted": counts, "cascade": c.cascade == Some(true)}),
    )
    .await?;
    Ok(Json(
        json!({"id": id, "deleted": counts, "casObjects": "collected by the next reaper run once unreferenced"}),
    ))
}

/// Delete a bundle (Owner or Admin; refused under legal hold).
pub async fn delete_bundle(
    State(st): State<St>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    let b = load(&st, "bundle", &id).await?;
    let pid = b["projectId"].as_str().unwrap_or("").to_string();
    let proj = load(&st, "project", &pid).await?;
    require(&proj, &p, Perm::Manage)?;
    not_held(&proj)?;
    let counts = delete_docs(&st, &[("bundle".into(), id.clone())], Some(&pid))
        .await
        .map_err(Problem::internal)?;
    st.audit(&pid, &p, "bundle.delete", &id, json!({})).await?;
    Ok(Json(
        json!({"id": id, "deleted": counts, "casObjects": "collected by the next reaper run once unreferenced"}),
    ))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct MaintenanceReq {
    /// Only count what would be expired and collected.
    #[serde(default)]
    dry_run: bool,
}

/// Run retention expiry and the reaper now (instance operators only; counts only, no
/// project data). The same run happens on the worker's schedule.
pub async fn run_maintenance(
    State(st): State<St>,
    h: HeaderMap,
    raw: Bytes,
) -> ApiResult<Json<Value>> {
    let p = who(&st, &h)?;
    if !p.operator {
        return Err(Problem::denied("operator role required"));
    }
    let b: MaintenanceReq = if raw.is_empty() {
        MaintenanceReq::default()
    } else {
        body(&raw)?
    };
    let r = run(&st, now_ms(), b.dry_run)
        .await
        .map_err(Problem::internal)?;
    Ok(Json(serde_json::to_value(r).map_err(Problem::internal)?))
}
