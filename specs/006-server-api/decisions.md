# Decisions: REST API v1, jobs and governance

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

## Storage lifecycle, retention and recovery (CL-FR-37, CL-FR-38, CL-NFR-16, CL-NFR-21)

- **Retention classes.** Evidence (30 d: job results and events, bundles, drift check
  details, webhook events), raw material (7 d: schema source texts; the IR stays) and audit
  (90 d, never lower). Per-project periods live only in the project policy
  (`policy.retention`): `PUT /v1/projects/{id}/retention` and `PUT /v1/projects/{id}/policy` write
  the same versioned, hashed setting within the server limits (`retention.min`/`max`), and expiry
  reads it there. New projects copy `retention.defaults`, so a later change of the server default
  does not change the policy hash of existing projects.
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
  refuses with `CONFLICT` when annotation sets, mapping revisions, versions, approval requests,
  jobs, bundles, compositions or drift checks depend on the schema, unless `?cascade=true`. Backups are not rewritten; data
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
- **Storage quota.** Expired schema texts and deleted revisions are released from
  `usage.storageBytes` by the size they were charged with; deleting a project removes its quota.
- **Concurrent project changes.** Policy, membership and legal hold are separate atomic updates of
  the project document: none overwrites another, and two concurrent changes of the same part
  conflict (`CONFLICT`) instead of one being lost.
- **Maintenance** (expiry, then collection) runs on worker processes every hour under a
  cross-process lock (PostgreSQL session advisory lock per schema), and on demand through
  `POST /v1/maintenance/run` (operators; counts only).
- **Transactional outbox.** Job admission (with its queue limit), cancellation, release by a
  draining worker and completion store the job, its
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

## Compatibility of the published contracts (SD-04)

- **Check.** `scripts/spec/contract_compat.py` compares `schemas/` with the latest `vX.Y.Z` tag in the
  history or, before the first release, with the merge base with `main` (a push to `main`: with the
  commit before it). It fails when the base cannot be resolved.
- **Direction.** Mappings, loss policies, fixtures, requests and tool arguments are inputs: what was valid
  stays valid. Responses and tool results are outputs: nothing new may appear where the old contract
  excluded it, so a new enum value is breaking. The IRs, obligations, reports, stored results and the
  bundle manifest are written and read again, so both rules apply.
- **Stricter than the schemas.** Removing a property is breaking even where unknown properties are allowed,
  because a client that sends or reads it silently loses it. What the check cannot compare is reported for
  review, never passed.
- **Intended breaks** are listed in `specs/contract-breaks.json` with the exact finding and a reason. An
  entry that matches nothing fails the check, so it is removed once the base contains the change.

## Policy, approvals and reviewed semantics

- **Policy lives on the project document.** `aiConsent` and `allowSelfApproval` stay top-level
  (existing clients read them); the other fields sit under `policy`. The hash is the sha256 of the
  canonical JSON of the effective policy (defaults filled in), so legacy projects without a stored
  policy hash the same way. An unchanged value creates no version.
- **Consent values.** `aiConsent` is "off" | "local" | "external"; legacy `true` reads as "local"
  and `false` as "off". Every model-backed feature reads it through `api_policy::ai_consent`.
- **requireVerified=false** lets any writer export explicitly (`allowUnverified`); it never marks
  anything verified, and artifacts and bundles exported that way report `unverified: true` forever.
  **strictGate=true** refuses unverified exports whoever asks. **requireSignature=true** refuses
  bundle export on a server without a signing key and requires a signature in `bundles/{id}/verify`.
  **retention** is stored and versioned; workers expire by it (Storage lifecycle, above).
- **Approval requests** expire after `ttlSeconds` (60 s to 7 days, default 1 day). `state` reads
  `expired` once past the expiry; expired requests can be neither approved nor used.
- **Domain reviewers.** `lossPolicy.reviewer` is text inside the mapping and cannot authorize
  anything (its author could name anyone). The project policy's Owner-managed `domainReviewers`
  list decides; empty means every Owner, Admin and Reviewer. The author of a weakening revision
  never approves it, whatever `allowSelfApproval` says; personal mode (one local owner) is exempt.
- **Weakenings are computed against the latest approved, non-revoked version** of the mapping; the
  first version lists every approved assumption (equivalences, tolerances, domain rules, allowed
  loss, complement).
- **Annotation sets** are applied in approval order (a later set replaces the annotations of the
  fields it names), only to the revision whose source digest they were reviewed for. Approving or
  revoking an applied set marks the jobs and bundles of every mapping version built on that
  revision stale (`staleAnnotationSetId`).
- **Approved references** are never fetched: the text is uploaded and pinned by digest. One active
  reference per URI; revoking one leaves existing revisions as they are.
- **Bundle manifest body stays the signed manifest.** `GET /bundles/{id}/manifest` reports
  staleness in `X-ContractLens-Stale` / `X-ContractLens-Unverified` headers instead of adding
  fields, so the body still matches the signature.
- **SSE re-authorization** runs every 2 s; on revocation the stream ends with an `end` event whose
  data is `{"reason": "access revoked"}`.
- **Audit export** streams page by page (500 events) in (`at`, id) order and records
  `audit.export` when it starts and `audit.export.complete` with the number of events sent.
- **GitLab token mode** is opt-in per binding (`auth: gitlab-token`). Deliveries are deduplicated by
  `X-Gitlab-Event-UUID` and by body digest.
