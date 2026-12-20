# Backup, restore, migrations and retention (team profile)

Operator runbook for CL-NFR-21 (backup and measured restore), CL-FR-38 (team storage, Helm,
recovery) and CL-FR-37 (retention, delete/revoke, legal hold). Technical specification §17.3,
§17.4, §19 and §22.

## What a backup holds

| Part | Source | File |
|---|---|---|
| Metadata (projects, revisions, approvals, jobs, audit, outbox) | PostgreSQL, `pg_dump -Fc` | `metadata.dump` |
| Data volume: filesystem CAS (`cas/`, objects named by their SHA-256) and server files | `/var/lib/contractlens` | `data.tgz` |
| Deployment configuration and secret references | `deploy/compose/docker-compose.yml`, server config, `secret-refs.txt` | `config.tgz` |
| Manifest: UTC time, WAL LSN, schema version, CAS kind, object count and digests | | `manifest.json` |
| Checksums of every file above | `sha256sum` | `SHA256SUMS` |

The Compose secret files (`.pg_password`, `.api_tokens`, `.signing_key`, `.ai_token`, `.ai_key`,
`.s3_credentials`) and `.env` are included only in encrypted backups
(`--encrypt age:RECIPIENT` or `--encrypt gpg:RECIPIENT`); otherwise only their names and
sources are recorded. With `--encrypt` every payload file is encrypted before it is
checksummed. The metadata dump contains token hashes and project data: store backups as
confidential, off the host, and encrypt them at rest.

While the data volume is archived, the backup holds `cas/.backup-running`; the CAS
collector deletes nothing while that marker is younger than six hours, so every object the
dump (taken first) references is in the archive.

## Running backups

* **Manual (Compose):** `scripts/backup.sh [--out DIR] [--encrypt age:RECIPIENT]` from the
  repository root with the stack up.
* **Scheduled (Compose):** `docker compose -f deploy/compose/docker-compose.yml --profile backup up -d`
  starts the `backup` service: a backup every `CONTRACTLENS_BACKUP_INTERVAL` seconds (900)
  into the `backups` volume, keeping the newest `CONTRACTLENS_BACKUP_KEEP` (96, one day).
  Copy the volume off the host (for example with the host's own backup tool).
* **Scheduled (Helm):** `backup.enabled=true` adds a CronJob (`backup.schedule`, default
  `*/15 * * * *`) writing to the `<release>-backups` volume (kept on uninstall), with its own
  default-deny NetworkPolicy (egress to PostgreSQL and DNS only), and a pre-upgrade hook that
  dumps the metadata before every `helm upgrade`. The chart ships a copy of
  `scripts/backup.sh` (`deploy/helm/contractlens/files/backup.sh`); keep both identical.
  `backup.image` must carry `pg_dump` of the server's major version or newer.
* **Freshness metric:** with `CONTRACTLENS_BACKUP_METRICS_FILE` set (the Compose service
  writes `/backups/metrics/contractlens_backup.prom`) a successful run writes
  `contractlens_backup_last_success_timestamp_seconds` for a textfile collector. Alert when
  it is older than two intervals.

With `cas.kind: s3` the bucket is not copied by these jobs: enable versioning (or
replication) on the bucket and keep object versions at least as long as backups are kept;
the manifest then records `"kind": "s3"` and no digests.

## Recovery point and recovery time

The schedule bounds the age of the newest *successful* base backup; it does not by itself
bound data loss. A failed or slow backup, a backup that cannot be restored, or a lost backup
volume all make the recovery point older. The only evidence for an RPO or RTO is a measured
restore: run the drill below on the reference environment and keep its report. The
reference RPO ≤ 15 min / RTO ≤ 2 h targets (CL-NFR-21) are certified by the owner from such
measurements; they are not a guarantee for arbitrary infrastructure. For a recovery point
closer to the failure, add WAL archiving (PITR, below) and measure again.

## Verify and restore

`scripts/backup.sh --verify DIR [--identity FILE]` checks `SHA256SUMS`, decrypts, unpacks
and re-hashes every CAS object against its name and against the manifest count, without
touching the running system.

`scripts/backup.sh --restore DIR [--identity FILE] [--yes]`:

1. Runs the full verification above. Nothing is stopped or dropped before it passes.
2. Restores the dump into a fresh database `contractlens_restore` (the live database is
   untouched) and reports its document count.
3. Stages the data volume content in `<data>/.restore-staging` on the same volume.
4. Asks for confirmation (unless `--yes`), stops API and workers, terminates remaining
   sessions, renames the live database to `contractlens_pre_restore_<time>` and
   `contractlens_restore` to `contractlens`, moves the live data volume content to
   `<data>/.pre-restore-<time>` and the staged content into place (renames), and starts
   API and workers again. Startup applies pending migrations; a dump from a newer release
   is refused (see Upgrades).
5. Keeps the previous database and files for rollback. Once the restored system is
   confirmed (jobs readable, `POST /v1/bundles/{id}/verify` with `{"replay": true}` valid),
   drop them: `DROP DATABASE contractlens_pre_restore_<time>` and remove
   `<data>/.pre-restore-<time>`.

Direct mode (`CONTRACTLENS_BACKUP_MODE=direct`) runs the same steps inside a container that
has the PostgreSQL client tools (`PGHOST`, `PGUSER`, `PGPASSWORD`/`PGPASSFILE`) and the data
volume (a backup also accepts the server's `CONTRACTLENS_DATABASE_URL_FILE` and
`CONTRACTLENS_DATABASE_PASSWORD_FILE`); on Kubernetes scale API and workers to zero yourself before the swap step (the
script stops Compose services only). The restoring role needs `CREATEDB`.

## Restore drill

`CONTRACTLENS_TOKEN=<token> scripts/restore-drill.sh [--report FILE]` runs against a
*drill* Compose stack (it is destructive): it seeds a verified mapping and a bundle (or
uses `--bundle ID --job ID`), backs up, drops the database and wipes the data volume,
restores, and checks that the job reads back unchanged, every CAS object of the manifest is
present with its digest, and the bundle replays (`POST /v1/bundles/{id}/verify`,
`{"replay": true}`). The JSON report records `backupSeconds`, `restoreSeconds` (from the
start of the restore until the API serves the job again), CAS counts and the checks. Run it
regularly (a nightly CI job is proposed) and after every change to storage or this script.

Seeding approves a mapping, so it needs a second principal (separation of duties): set
`CONTRACTLENS_REVIEWER=<principal>` and `CONTRACTLENS_REVIEWER_TOKEN=<its token>`; the
reviewer is added to the synthetic drill project as `Reviewer`. Without them the drill
project is created with `allowSelfApproval` (acceptable on a drill stack only).
`CONTRACTLENS_API` (default `http://127.0.0.1:8080`) and `CONTRACTLENS_COMPOSE` (the
Compose command, for another project name or override files) point the drill and
`scripts/backup.sh` at the drill stack.

## Point-in-time recovery (optional)

`deploy/compose/docker-compose.pitr.yml` turns on WAL archiving (`archive_timeout=60`) into
the `wal-archive` volume. To recover to a point in time: restore the newest base backup
taken before that point into a fresh PostgreSQL data directory (`pg_basebackup` for
physical base backups; the logical `metadata.dump` cannot replay WAL), set
`restore_command = 'cp /wal-archive/%f %p'` and `recovery_target_time`, create
`recovery.signal`, start PostgreSQL, then restore the CAS from the newest `data.tgz` taken
after the target time (CAS objects are immutable, so a newer archive is a superset of what
the recovered metadata references, unless retention collected objects in between; the
collector never deletes an object still referenced at collection time). Verify with the
drill checks. Copy the WAL archive off the host; the achieved RPO must be measured.

## S3-compatible CAS

`cas` in the server configuration (or `CONTRACTLENS_CAS_*`): `kind: s3`, `bucket`,
`endpoint`, `region`, `prefix`, `credentialsFile` (JSON `{"accessKeyId", "secretAccessKey"}`
or two lines; never in the configuration or the environment), `allowHttp` (private
endpoints only). Every read re-hashes the object (a mismatch is `INTERNAL_ERROR`, never the
bytes); a write of an existing digest verifies the stored object and rewrites it when it
does not match. Helm: `cas.kind=s3`, `cas.s3.*`, `cas.s3.credentialsSecret` (key
`credentials.json`) and `cas.s3.egressTo` (NetworkPolicy peers of the endpoint; required).

Compose: `deploy/compose/init-s3.sh`, then
`docker compose -f deploy/compose/docker-compose.yml -f deploy/compose/docker-compose.s3.yml --profile s3 up -d`
runs SeaweedFS (Apache-2.0) on the internal network. The image tag in that file and in
`scripts/test-s3.sh` (the contract test) is a placeholder pin: the owner approves the image
and its license, then pins it by digest. MinIO (AGPL) is not a default dependency.

## Upgrades and migrations

The PostgreSQL schema is versioned (`cl_schema_version`). Every server process applies
pending migrations at startup under an advisory lock (replicas starting together wait for
one migrator), and refuses to start when the database is newer than the binary supports.
`contractlens-server migrate` applies migrations and prints a JSON report;
`contractlens-server migrate --check` only reports (exit 1 when migrations are pending).
Helm runs `migrate` as a pre-install/pre-upgrade hook Job (`migrations.job`), after the
pre-upgrade dump.

Migrations are additive and readable by the previous release (rows written by older
releases keep working, for example documents without exact text). Rollback of the binary
after a migration is a roll-forward fix or a restore of the pre-upgrade dump with the
previous release; rehearse an upgrade by restoring a backup into a scratch database and
running `migrate` against it.

The file store (personal mode, no `databaseUrl`) belongs to one process: it is locked
(`<data>/meta/.lock`), and `role: api` or `role: worker` is refused without PostgreSQL.

## Retention, deletion and legal hold

Per-project retention (CL-FR-37) is part of the project policy, so every change is a new,
hashed and audited policy version. New projects start with `retention.defaults` of the server
configuration; `retention.min` and `retention.max` bound every project (audit never below 90
days):

| Class | Default | What expires |
|---|---|---|
| Evidence (`evidenceDays`) | 30 days | finished job results and events (the job becomes a tombstone: `result` null, `purgedAt`, `purgedVerdict`, stale), bundles (`sha256` null), drift check details, webhook events |
| Raw material (`rawDays`) | 7 days | schema source texts (`textRef` null; the imported IR stays) |
| Audit (`auditDays`) | 90 days | audit records, including those of deleted projects; each expiry run is itself audited (`retention.expire`) |

* `GET /v1/projects/{id}/retention`, `PUT /v1/projects/{id}/retention` (Owner/Admin, within
  the limits, audited); `PUT /v1/projects/{id}/policy` with `retention` is equivalent.
* `POST /v1/projects/{id}/legal-hold` `{"hold": true|false, "reason": ".."}`: Owner only,
  audited. A held project is skipped by expiry and refuses every deletion.
* `DELETE /v1/projects/{id}` (Owner), `DELETE /v1/schemas/{id}` (Owner/Admin; with derived
  annotation sets, mapping revisions, versions, approval requests, jobs, bundles, compositions
  or drift checks only with `?cascade=true`), `DELETE /v1/bundles/{id}`. Audit records stay for the audit period.
  Expired texts and deleted revisions give their space back to the project's storage quota;
  deleting a project also removes its quota, policy history and service principals.
* Expired or deleted evidence fails closed: compile and bundle refuse purged proofs with
  `APPROVAL_REQUIRED` until the version is verified again. Approved mapping versions and
  approvals are not evidence and do not expire; revocation stays the explicit path.
* Maintenance runs on workers every `retention.intervalSecs` (3600; one run at a time across
  processes) and on demand by an operator: `POST /v1/maintenance/run` `{"dryRun": true}`.
  It expires per policy, then collects: CAS objects no live document references and not
  written within `casGraceSecs` (3600, at least 600), temporary files older than
  `tmpGraceSecs`, idempotency records after `idempotencyDays` (7, far past the retry
  window), webhook delivery records after `deliveryDays` (90; GitHub-style signatures carry
  no timestamp, so a delivery id must be remembered much longer than any signature window),
  delivered outbox entries after a day and undelivered ones after `outboxDays`, and events
  of jobs that no longer exist. Collection is audited (`cas.collect`, instance-wide).

Backups are not rewritten: expired or deleted data remains in backups until they expire by
rotation (`keep` × interval for the scheduled backups, plus the retention of any off-site
copy). The time until data is gone everywhere is the retention period plus the backup
rotation; document both for data subjects. A restore brings back data that expired after
the backup was taken; the next maintenance run expires it again.
