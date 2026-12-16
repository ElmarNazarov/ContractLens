# Decisions: REST API v1, jobs and governance

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

## Storage lifecycle, retention and recovery (CL-FR-37, CL-FR-38, CL-NFR-16, CL-NFR-21)

- **Retention classes.** Evidence (30 d: job results and events, bundles, drift check
  details, webhook events), raw material (7 d: schema source texts; the IR stays) and audit
  (90 d, never lower). Per-project periods live on the project document (`retention`), set
  through `PUT /v1/projects/{id}/retention` within server limits (`retention.min`/`max`).
  Approved mapping versions and approvals are not evidence and never expire; revocation
  stays the explicit way to withdraw them.
- **Fail closed by tombstone.** An expired job keeps its identity and state but loses
  `result`, `error` and lease, and gets `purgedAt`, `purgedVerdict`, `purgeReason` and
  `staleAt`/`staleReason`: every gate that needs a verified result (compile, bundle,
  explicit `verificationJobId`) refuses it with `APPROVAL_REQUIRED` without any gate code
  knowing about retention. Expired bundles keep their document without `sha256`/`manifest`.
- **Legal hold** is `legalHold {setBy, setAt, reason}` on the project, Owner only, audited
  (`project.legal_hold.set`/`.release`); expiry skips held projects and every DELETE is
  refused with `CONFLICT`.
- **Deletion.** `DELETE /v1/projects/{id}` (Owner) removes every document of the project
  except its audit trail, which expires by the audit period. `DELETE /v1/schemas/{id}`
  refuses with `CONFLICT` when mapping revisions, versions, jobs, bundles, compositions or
  drift checks depend on the schema, unless `?cascade=true`. Backups are not rewritten; data
  disappears from them by rotation.
- **CAS references** follow a naming convention: string values under `sha256` or keys ending
  in `Ref`, and arrays under keys ending in `Refs`. `sourceDigest`/`irDigest` name content,
  not stored objects. New CAS-backed fields must follow it, or the collector deletes them.
- **CAS collection** deletes an object only when no live (non-audit) document references it
  and its pin (`cl_cas.touched_at`, or the file mtime) is older than the grace period
  (default 1 h, minimum 10 min). Writers pin before they check or write; the collector
  locks the pin row (`SELECT … FOR UPDATE`) and re-checks it before deleting, and an
  in-process lock covers the same process. Invariant: a blob is referenced by a committed
  document within the grace period of its write. A backup holds `cas/.backup-running` and
  collection pauses meanwhile.
- **Housekeeping windows.** Idempotency records 7 d; webhook delivery records 90 d
  (GitHub-style signatures carry no timestamp, so replay protection depends on remembering
  delivery ids far longer than any signature window); delivered outbox entries 1 d,
  undelivered 7 d; temporary files 1 h.
- **Maintenance** (expiry, then collection) runs on worker processes every hour under a
  cross-process lock (PostgreSQL session advisory lock per schema), and on demand through
  `POST /v1/maintenance/run` (operators; counts only).
- **Transactional outbox.** Job creation, cancellation and completion store the job, its
  events and one outbox entry per event (`job:<id>:<seq>`, ids and states only) in one
  transaction (PostgreSQL: per-job advisory lock, then the row lock; file store: one mutex,
  with the document restored if the event write fails). Delivery is at least once;
  consumers deduplicate by key. No dispatcher runs by default until an outbound notifier
  exists.
- **Migrations** are versioned (`cl_schema_version`, `crate::migrate::MIGRATIONS`), applied
  in one transaction under a per-schema advisory lock at startup and by
  `contractlens-server migrate`; a database newer than the binary is refused. New DDL is a
  new version, additive and readable by the previous release.
- **Process roles.** The file store is private to one process (exclusive lock file);
  `role: api`/`worker` require PostgreSQL.
- **S3 CAS** uses `object_store` 0.13 (Apache-2.0); credentials only from a file. Puts HEAD
  the object and verify an existing one by digest before skipping the upload. The test
  server image (SeaweedFS, Apache-2.0) awaits owner approval; MinIO (AGPL) is not a default.
- **Backups** (`scripts/backup.sh`): dump first, then the data volume under the collection
  pause, manifest with LSN, schema version and CAS digests, optional age/gpg encryption;
  restore verifies everything and restores into a fresh database before it stops or drops
  anything, then swaps by rename and keeps the previous state. RPO/RTO are only claimed from
  measured drills (`scripts/restore-drill.sh`).
