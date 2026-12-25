# Operations runbook

For the team deployment (Compose on one host, or the Helm chart). Every setting is listed in
[configuration.md](configuration.md), every metric in [metrics.md](metrics.md). This page
describes what the shipped server, scripts and charts do; where something is not automated it
says so.

## Health

| Check | Meaning | Used by |
|---|---|---|
| `GET /health` | The process serves HTTP (liveness) | Compose api healthcheck (`contractlens-server probe --http 127.0.0.1:8080/health`), Kubernetes liveness and startup probes |
| `GET /ready` | 200 when the process accepts work; 503 `draining` after SIGTERM, 503 `unavailable` when the metadata store does not answer | Kubernetes readiness probe |
| `contractlens-server probe [--ready] [--max-age 30]` | The heartbeat file (`CONTRACTLENS_HEARTBEAT_FILE`, rewritten every 5 s) is fresh; with `--ready`, the process is not draining and its store answered | Worker healthcheck (workers have no listener), image `HEALTHCHECK` |
| `GET /v1/worker-pools` | Queued and running job counts | People |
| `GET /metrics` | Counters and gauges (operators, or the metrics port) | Prometheus |

Logs are JSON lines on stderr in team mode (`docker compose logs api worker`,
`kubectl logs`). Every line of a request carries its `request_id`; the same id is in the
`x-request-id` response header and in the `requestId` of every problem response, so a user's
error report leads to its log lines: `docker compose logs api | grep '<request id>'`.

## Alerts and actions

Alert rules are shipped separately; this table maps each condition to the first action.

| Condition (metric) | Likely cause | Action |
|---|---|---|
| `contractlens_queue_depth` grows while `contractlens_jobs{state="running"}` stays flat | No worker is claiming: workers down, crash-looping, or every project at its running cap | Check worker health and logs (below); check `quotas.maxRunningJobsPerProject` and per-project quotas; scale workers |
| `increase(contractlens_lease_expired_total[15m]) > 0` | A worker died or stalled while holding a job (OOM kill, node loss) | Find the worker restarts (`kubectl get pods`, `docker compose ps`); check memory limits against `quotas.maxSolverMemoryMb`; the job was retried automatically, its `attempts` counts the lost run |
| `contractlens_jobs_released_total` rises outside a rollout | Workers are being stopped repeatedly (evictions, autoscaler) | Check events and PodDisruptionBudgets; released jobs are requeued without counting an attempt |
| `contractlens_witnesses_total{validated="false"}` above 0 | A counterexample did not replay on the reference interpreter | Treat as a verifier defect: such witnesses are never shown as violations, but report the job id to the maintainers |
| `rate(contractlens_solver_timeouts_total[1h])` high | Profiles too small for the workload, or overloaded workers | Results stay UNKNOWN (never PROVED); review profiles or worker CPU |
| 5xx share of `contractlens_http_requests_total` high | Store unreachable, disk full, internal error | `/ready`; database connectivity; error log lines (they carry the request id) |
| `/ready` failing on all API replicas | Metadata store down | Restore the database; the API recovers without a restart |
| `contractlens_webhook_rejections_total{reason="signature"}` rising | Sender uses an old secret, or forged deliveries | Check a pending secret rotation (below); otherwise treat as an attack and review the source addresses at the proxy |
| `contractlens_quota_rejections_total` rising | A project at its limit | Confirm with the project owners; raise its quota with `PUT /v1/projects/{id}/quota` (operator) |
| `contractlens_provider_calls_total{outcome="error"}` rising | AI worker down or provider failing | AI worker logs; suggestions fall back to the deterministic drafter on request |
| `time() - contractlens_backup_last_success_timestamp_seconds > 2 * interval` | Backups not running | Run `scripts/backup.sh` by hand and check its output (below) |
| `contractlens_cas_bytes` near the volume size | Store volume filling | Extend the volume; storage quotas limit per-project growth |
| Certificate expiry (from your TLS proxy or `tls.certFile`) | | Renew; the server reads `tls.certFile` at startup, so restart the API pods |

## Stopping, restarting, upgrading

SIGTERM starts a drain: `/ready` turns 503, server-sent event streams end with an `end` event
(clients reconnect with `Last-Event-ID` to another replica), workers stop claiming, running jobs
get `drainTimeoutMs` (60 s) to finish and are otherwise released back to the queue: the lease is
cleared, the job returns to `queued`, a `released` event is written and the attempt is not
counted. Another worker picks it up. The grace periods (Compose `stop_grace_period`, Helm
`terminationGracePeriodSeconds`) exceed the drain timeout. A second SIGTERM exits at once.

Rolling restart (picks up rotated files that are read at startup):

```sh
docker compose -f deploy/compose/docker-compose.yml up -d --no-deps --force-recreate worker api
kubectl rollout restart deployment/<release>-worker deployment/<release>-api
```

### Upgrade

1. Take a backup (below) and keep it until the upgrade is accepted.
2. Read the release notes for metadata schema changes.
3. Compose: `docker compose -f deploy/compose/docker-compose.yml build && docker compose -f deploy/compose/docker-compose.yml up -d`.
   The first server to start migrates the database inside one transaction under an advisory
   lock; the others wait for it.
   Helm: `helm upgrade <release> deploy/helm/contractlens -f values.yaml`. The pre-upgrade hook
   Job runs `contractlens-server migrate` before any pod is replaced; a failed migration stops
   the upgrade with the old pods still serving.
4. Check `/ready`, `GET /v1/capabilities` and one verification job.

Compose stacks created before the secret files: `init.sh` refuses to overwrite an existing
`.env`. Move the credentials out of `.env` by hand: write the `CONTRACTLENS_TOKENS` entries one
per line into `deploy/compose/.api_tokens`, a new seed into `.signing_key` (see "Secrets and
rotation"), keep `.pg_password`, and remove `PG_PASSWORD` and `CONTRACTLENS_TOKENS` from `.env`.

### Rollback

- Same metadata schema version: deploy the previous image (`helm rollback <release>`, or the
  previous image tag in Compose).
- After a schema migration: an older binary refuses to start against the newer schema ("database
  schema version N is newer than this server"), so it cannot corrupt it. Restore the backup taken
  in step 1 with the previous version, then deploy the previous image. Work done after the
  upgrade is lost; export what is needed (bundles, audit) first.

## Worker recovery

- Crashed or killed worker: its jobs are reclaimed after `leaseMs` (120 s) by any live worker and
  run again (`attempts` increments; jobs fail after their retry budget). No manual action.
  CI exercises this by killing the worker container during a job (`scripts/ops/worker_crash.py`).
- Worker stuck (heartbeat fresh, no progress): `GET /v1/verification-jobs/{id}/events` shows the
  last obligation; cancel the job (`POST .../cancel`, Operator role) and restart the worker.
  Cancellation is cooperative between obligations; the remaining obligations end UNKNOWN, never
  PROVED.
- Worker never ready: `contractlens-server probe --ready` explains (`draining` or `metadata store
  unavailable`); check the database URL and password files.

## Access revocation

| What | How | Takes effect |
|---|---|---|
| Static token | Remove its line from the tokens file (Compose `.api_tokens`, Helm key `tokens` of `existingSecret`) | On SIGHUP or within 30 s (file change); Kubernetes updates mounted Secrets within about a minute |
| Static token, time-boxed | Add `:exp=UNIXSECONDS` to its line | At that time |
| Service principal | `POST /v1/service-principals/{id}/revoke` (Owner or Admin of its project) | Next request |
| Project member | `POST /v1/projects/{id}/members` with `{"principal": "<name>", "role": null}` (Owner or Admin; Owners for Owner/Admin members) | Next request |
| OIDC user | Disable in the identity provider (tokens stay valid until `exp`), and remove the `oidc:<sub>` project membership for immediate effect | Next request |
| OIDC signing key | Remove it from the pinned JWKS file | On SIGHUP or file change |

Revocations and membership changes are in the project audit log
(`GET /v1/projects/{id}/audit/export`).

## Secrets and rotation

| Secret | Where | Rotation |
|---|---|---|
| API tokens | Tokens file | Add the new hash (`contractlens-server hash-token NEW`), hand out the token, remove the old line. Both work during the overlap. No restart |
| Service-principal tokens | Database (hash only) | `POST /v1/service-principals/{id}/rotate`: the new token is shown once, the old one stops at once |
| OIDC keys | Pinned JWKS file | Add the new key (with its `kid`), wait until the IdP signs with it, remove the old one. No restart |
| Instance webhook secret | `webhookSecretFile` | Copy the current file to `<file>.previous`, write the new secret, update the sender, delete `<file>.previous`. No restart |
| Binding webhook secrets | `webhookSecretsDir/<projectId>/<secretRef>` | Same, with `<secretRef>.previous` |
| Database password | `.pg_password` / `database-password` key | Set the new password in PostgreSQL (`ALTER ROLE contractlens PASSWORD '...'`), update the file, rolling restart of api and worker |
| Bundle signing key | `.signing_key` / `signingKeySecret` | Write a new seed (`head -c 32 /dev/urandom \| od -An -tx1 \| tr -d ' \n'`), rolling restart. Bundles signed before stay verifiable with the old public key: publish both public keys to the consumers that verify bundles |
| AI worker token | `.ai_token` (Compose) / `aiWorker.tokenSecret` | Write the new token, restart the AI worker and the API together (calls fail in between) |
| TLS certificate | Proxy, or `tls.certFile` | Renew; restart the API pods when the server terminates TLS itself |

In Compose, secrets are files bind-mounted under `/run/secrets` (`deploy/compose/init.sh`
creates them); in Helm they are Secret volumes. Neither puts credentials in environment
variables, so `docker inspect` and `/proc/<pid>/environ` do not reveal them.

## Backup and restore check

Backups, restore, the drill, migrations and point-in-time recovery are described in
[backup.md](backup.md). In short: `scripts/backup.sh` writes a verified backup of the database,
the content-addressed store and the configuration; `scripts/backup.sh --verify <dir>` checks one
and `--restore <dir>` verifies it, then swaps it in and keeps the previous state. The Compose
`backup` profile and the Helm value `backup.enabled` run backups on a schedule. Nothing leaves
the machine.

Check a backup by restoring it into a scratch copy of the stack, never into production:

1. `scripts/backup.sh --verify <dir>`.
2. Start a second Compose project (`docker compose -p contractlens-check ...`) with fresh
   secrets, run `scripts/backup.sh --restore <dir>` against it.
3. `/ready` is 200; `GET /v1/projects` lists the expected projects; download one bundle and
   verify it (`POST /v1/bundles/{id}/verify` with `{"replay": true}`).
4. Remove the scratch project with its volumes.

## Retention and legal hold

Workers expire evidence, raw schema texts and audit records by the periods of each project's
policy and collect content-addressed objects nothing references any more
(`contractlens_retention_purged_total`, audit action `retention.expire`). Operators run it on
demand with `POST /v1/maintenance/run` (`{"dryRun": true}` only counts). An Owner places a legal
hold with `POST /v1/projects/{id}/legal-hold`: expiry skips the project and deletion is refused.
Classes, periods and deletion: [backup.md](backup.md). The audit log of a project can be
exported with `GET /v1/projects/{id}/audit/export` (NDJSON). Storage per project is bounded by
`quotas.maxStorageBytesPerProject`; expired texts and deleted revisions give their space back.

## Capacity

- Each worker process runs `workers` jobs at once; each obligation's solver memory is capped by
  the profile (at most `quotas.maxSolverMemoryMb`).
- `quotas.maxRunningJobsPerProject` keeps one project from occupying every worker; the claim order
  favours the project with the fewest running jobs.
- `maxQueuedJobsPerProject` bounds the queue per project (429 beyond it).
