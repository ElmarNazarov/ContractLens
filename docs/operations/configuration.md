# Server configuration

`contractlens-server` reads its settings in this order; later sources win:

1. the configuration file: `--config FILE` or `CONTRACTLENS_SERVER_CONFIG` (YAML or JSON, keys in
   camelCase, unknown keys are rejected);
2. environment variables (table below);
3. the flags `--bind`, `--data` and `--role`.

Secrets are always files: give a path (`*File` keys, `*_FILE` variables), never the secret itself.
The server trims surrounding whitespace from secret files. The tests in
`crates/server/tests/docs.rs` check this page against the code: every key of the
configuration structs and every variable the server reads must appear here.

## Subcommands

| Command | Purpose |
|---|---|
| `contractlens-server [--config FILE] [--bind ADDR] [--data DIR] [--role api\|worker\|all]` | Run the API, the job worker, or both |
| `contractlens-server hash-token TOKEN` | Print the SHA-256 of a bearer token for the token list |
| `contractlens-server probe [--ready] [--max-age SECONDS] [FILE]` | Exit 0 when the heartbeat file (default `CONTRACTLENS_HEARTBEAT_FILE`) is younger than `--max-age` (default 30 s); with `--ready`, also when the process is not draining and its database answers |
| `contractlens-server probe --http HOST:PORT/PATH` | Exit 0 when a plain HTTP GET returns 2xx (container health checks without curl) |
| `contractlens-server migrate [--check] [--config FILE]` | Apply PostgreSQL metadata migrations, print a JSON report and exit (Helm pre-upgrade hook); exit 5 on failure. With `--check`, only report: exit 1 when migrations are pending |

Exit codes: 2 for usage or configuration errors, 5 when startup fails (store, TLS, bind,
transport policy), 130 when a second SIGTERM/SIGINT interrupts a drain.

## Keys

### Process

| Key | Default | Meaning |
|---|---|---|
| `mode` | `personal` | `personal`: loopback only, implicit local owner. `team`: bearer tokens or OIDC required |
| `bind` | `127.0.0.1:8080` | Listen address of the API |
| `role` | `all` | `api`, `worker` or `all` (both in one process) |
| `dataDir` | `data` | Data directory: the filesystem content-addressed store (shared by API and workers, see `cas.dir`) and, without `databaseUrl`, the file metadata store |
| `workers` | `2` | Jobs one worker process runs at once |
| `maxQueuedJobsPerProject` | `50` | Queued plus running jobs a project may have; more are refused with 429 `RESOURCE_LIMIT` (admission is atomic) |
| `maxBodyBytes` | `8388608` | Largest request body |
| `leaseMs` | `120000` | Job lease. A worker renews it while it runs a job; when a worker dies, the job is claimed again after the lease lapses and the attempt is counted |
| `drainTimeoutMs` | `60000` | After SIGTERM: how long running jobs may still finish before their leases are released (the job goes back to the queue, the attempt is not counted); for the API, how long open requests may finish |
| `heartbeatFile` | none | File rewritten every 5 s with the process state, read by `contractlens-server probe` |

### Metadata store

| Key | Default | Meaning |
|---|---|---|
| `databaseUrl` | none | PostgreSQL URL; without it the server uses the file store under `dataDir`, which belongs to one process (locked; `role` must be `all`) |
| `databasePasswordFile` | none | File with the PostgreSQL password, so the URL and the environment carry none |

At startup the server applies migrations in one transaction under a PostgreSQL advisory lock
(several replicas may start at once) and refuses to start when the database schema version is
newer than the binary (a rollback after an upgrade that changed the schema; restore the backup
taken before the upgrade instead).

### Content-addressed store (`cas`)

Schema texts, solver queries, compiled artifacts and bundles. Every read re-hashes the bytes.
S3 and backup details: [backup.md](backup.md).

| Key | Default | Meaning |
|---|---|---|
| `cas.kind` | `fs` | `fs` (a directory) or `s3` (a private S3-compatible bucket) |
| `cas.dir` | `<dataDir>/cas` | Directory of the filesystem store |
| `cas.bucket` | none | Bucket name (`s3`) |
| `cas.endpoint` | none | Endpoint URL; without it AWS S3 in `cas.region` |
| `cas.region` | `us-east-1` | Region |
| `cas.prefix` | none | Key prefix inside the bucket |
| `cas.credentialsFile` | none | File with the S3 credentials: JSON `{"accessKeyId", "secretAccessKey"}` or two lines |
| `cas.allowHttp` | `false` | Allow a plain-HTTP endpoint (private networks only) |

### Retention and maintenance (`retention`)

The periods of a project are part of its policy (`GET /v1/projects/{id}/policy`, also
`/retention`); classes, deletion and legal hold are described in [backup.md](backup.md).
Periods are objects with `evidenceDays`, `rawDays` and `auditDays`.

| Key | Default | Meaning |
|---|---|---|
| `retention.defaults` | 30, 7, 90 days | Periods a new project starts with |
| `retention.min` | 1, 0, 90 days | Shortest periods a project may choose (audit never below 90) |
| `retention.max` | 3650, 30, 3650 days | Longest periods a project may choose |
| `retention.intervalSecs` | `3600` | Seconds between maintenance runs of the worker role (0: only on demand, `POST /v1/maintenance/run`) |
| `retention.casGraceSecs` | `3600` | Objects written within this time are never collected (at least 600) |
| `retention.tmpGraceSecs` | `3600` | Age after which temporary files of interrupted writes are removed (at least 600) |
| `retention.idempotencyDays` | `7` | Idempotency records |
| `retention.deliveryDays` | `90` | Webhook delivery and signature records (replay protection) |
| `retention.outboxDays` | `7` | Undelivered outbox entries (delivered ones are dropped after a day) |

### Authentication (`auth`)

| Key | Default | Meaning |
|---|---|---|
| `auth.tokens` | `[]` | Static tokens: objects with `sha256` (hex SHA-256 of the token), `principal`, `operator` (instance operator, default false) and `expiresAt` (Unix seconds, optional) |
| `auth.tokensFile` | none | File of static tokens, one `principal:sha256hex[:operator][:exp=UNIXSECONDS]` per line (`#` comments, commas also separate). Re-read on SIGHUP and when its modification time changes (checked every 30 s); a file that fails to parse leaves the previous tokens in force |
| `auth.oidc.issuer` | | Required `iss` claim |
| `auth.oidc.audience` | | Required `aud` claim |
| `auth.oidc.jwksFile` | | Pinned JWKS file (keys are never fetched at request time); reloaded like the tokens file |
| `auth.oidc.principalClaim` | `sub` | Claim that names the principal; members are added as `oidc:<value>` |
| `auth.oidc.algorithms` | RS256, RS384, RS512, PS256, PS384, PS512, ES256, ES384, EdDSA | Accepted JWS algorithms. HMAC and `none` are never accepted; a key whose JWK names an `alg` accepts only that algorithm |

OIDC validation: signature against the pinned key (`kid` required when the set holds more than
one key; symmetric `oct` keys are refused when the file is loaded), `exp`, `nbf`, `iss` and
`aud` required and checked, a non-empty principal claim.

Project-scoped service principals (CI pipelines, automation) are created through the API
(`POST /v1/projects/{id}/service-principals`, Owner or Admin) and need no configuration. Their
tokens (`clsp_...`) expire (default 30 days, at most 90), are stored as hashes and are checked
against the database on every request, so rotation and revocation take effect at once.

### Transport (`tls`)

| Key | Default | Meaning |
|---|---|---|
| `tls.certFile` | none | PEM certificate chain; with `tls.keyFile` the API serves HTTPS itself (TLS 1.3 and 1.2, HTTP/2 and HTTP/1.1) |
| `tls.keyFile` | none | PEM private key (PKCS#8, PKCS#1 or SEC1) |
| `tls.terminatedBy` | none | `proxy`: a reverse proxy, ingress or mesh in front of the API terminates TLS |

A team-mode API on a non-loopback address refuses to start unless it serves TLS or
`tls.terminatedBy: proxy` is declared. Personal mode only binds to loopback. Workers have no
listener and are exempt.

### Bundles, webhooks and the AI worker

| Key | Default | Meaning |
|---|---|---|
| `signingKeyFile` | none | Hex Ed25519 seed (32 bytes, 64 hex characters) that signs exported bundles. Without it bundles are unsigned and a team server logs a warning at startup |
| `webhookSecretFile` | none | Instance-wide webhook signing secret. Re-read per delivery; during a rotation `<file>.previous` is accepted as well |
| `webhookSecretsDir` | none | Directory of per-project binding secrets: `<dir>/<projectId>/<secretRef>`; during a rotation `<secretRef>.previous` is accepted as well |
| `aiWorkerUrl` | none | AI worker base URL. Model-backed suggestions stay off unless it is set and the project consents |
| `aiWorkerTokenFile` | none | Bearer token presented to the AI worker (the worker's own `CONTRACTLENS_AI_TOKEN_FILE`) |

### Telemetry (`telemetry`)

| Key | Default | Meaning |
|---|---|---|
| `telemetry.logFormat` | `json` in team mode, `text` in personal mode | Log lines on stderr |
| `telemetry.logLevel` | `info` | Filter in `tracing` env-filter syntax, e.g. `info,contractlens_server=debug` |
| `telemetry.otlpEndpoint` | none | OpenTelemetry collector base URL; request and job spans are sent to `<url>/v1/traces` (OTLP/HTTP JSON). Incoming W3C `traceparent` headers are continued and a job continues the trace of the request that queued it |
| `telemetry.metricsBind` | none | Separate listener serving `GET /metrics` without authentication (e.g. `0.0.0.0:9464`) for an in-cluster scraper. Without it, `/metrics` on the API port answers instance operators only |
| `telemetry.metricsTextfileDir` | none | Directory of `*.prom` files whose backup metrics are appended to `/metrics` (only the backup and restore-drill metrics listed in [metrics.md](metrics.md)) |

Logs and spans carry route templates, ids, status codes and durations. They never carry
request or response bodies, schema text, sample or witness values, tokens or secrets; error
messages are redacted (credentials in URLs, quoted fragments) before they are logged.

### Plugins (`plugins`)

`plugins` maps a name to a plugin the operator installs; the default is none. Each entry has `dir` (a
directory with `plugin.json` and the module), `digest` (the required SHA-256 pin of the module), `version`
(optional pin) and `capabilities` (default `[schema-import]`; a runtime adapter needs `[runtime-adapter]`).
API and worker processes need the same entries. The server does not start when a plugin does not match, and
no endpoint can add one. See the [plugin adapter guide](../guides/plugin-adapters.md).

### Quotas (`quotas`)

Instance defaults. An instance operator overrides them per project with
`PUT /v1/projects/{id}/quota` (`maxQueuedJobs`, `maxRunningJobs`, `maxStorageBytes`,
`maxModelCallsPerDay`); members read the limits in force and the usage with `GET`.

| Key | Default | Meaning |
|---|---|---|
| `quotas.maxRunningJobsPerProject` | `4` | Jobs of one project running at once. Workers claim the oldest job of the project with the fewest running jobs, so a burst in one project does not starve the others |
| `quotas.maxStorageBytesPerProject` | `1073741824` | Bytes of schema and mapping revisions a project may store (0: unlimited); 429 `RESOURCE_LIMIT` beyond it |
| `quotas.maxModelCallsPerDay` | `200` | Model-backed suggestion calls per project and UTC day (0: none); 429 with `Retry-After` beyond it |
| `quotas.maxSolverMemoryMb` | `1024` | Largest solver memory a verification profile may request (422 `RESOURCE_LIMIT` above it). Keep it at or below the worker memory limit divided by `workers`, so the solver reaches its own limit (UNKNOWN) before the container is killed |

Profiles above the default profile also need the Approve permission (403 `POLICY_DENIED`
otherwise).

## Environment variables

| Variable | Key |
|---|---|
| `CONTRACTLENS_SERVER_CONFIG` | path of the configuration file |
| `CONTRACTLENS_MODE` | `mode` |
| `CONTRACTLENS_BIND` | `bind` |
| `CONTRACTLENS_ROLE` | `role` |
| `CONTRACTLENS_DATA_DIR` | `dataDir` |
| `CONTRACTLENS_DATABASE_URL_FILE` | `databaseUrl`, read from this file (wins over `CONTRACTLENS_DATABASE_URL`) |
| `CONTRACTLENS_DATABASE_URL` | `databaseUrl` (prefer the `_FILE` form or a password file: environment values show up in process listings and crash dumps) |
| `CONTRACTLENS_DATABASE_PASSWORD_FILE` | `databasePasswordFile` |
| `CONTRACTLENS_CAS_KIND` | `cas.kind` |
| `CONTRACTLENS_CAS_DIR` | `cas.dir` |
| `CONTRACTLENS_CAS_BUCKET` | `cas.bucket` |
| `CONTRACTLENS_CAS_ENDPOINT` | `cas.endpoint` |
| `CONTRACTLENS_CAS_REGION` | `cas.region` |
| `CONTRACTLENS_CAS_PREFIX` | `cas.prefix` |
| `CONTRACTLENS_CAS_CREDENTIALS_FILE` | `cas.credentialsFile` (the credentials themselves are never read from the environment) |
| `CONTRACTLENS_CAS_ALLOW_HTTP` | `cas.allowHttp` (`true` to allow) |
| `CONTRACTLENS_TOKENS_FILE` | `auth.tokensFile` |
| `CONTRACTLENS_TOKENS` | appended to `auth.tokens`, in the token-file syntax (comma-separated); prefer `CONTRACTLENS_TOKENS_FILE` |
| `CONTRACTLENS_SIGNING_KEY_FILE` | `signingKeyFile` |
| `CONTRACTLENS_WEBHOOK_SECRET_FILE` | `webhookSecretFile` |
| `CONTRACTLENS_WEBHOOK_SECRETS_DIR` | `webhookSecretsDir` |
| `CONTRACTLENS_AI_WORKER_URL` | `aiWorkerUrl` |
| `CONTRACTLENS_AI_TOKEN_FILE` | `aiWorkerTokenFile` |
| `CONTRACTLENS_HEARTBEAT_FILE` | `heartbeatFile`; also the default file of `probe` |
| `CONTRACTLENS_WORKERS` | `workers` |
| `CONTRACTLENS_LEASE_MS` | `leaseMs` |
| `CONTRACTLENS_DRAIN_TIMEOUT_MS` | `drainTimeoutMs` |
| `CONTRACTLENS_MAX_BODY_BYTES` | `maxBodyBytes` |
| `CONTRACTLENS_MAX_QUEUED_JOBS_PER_PROJECT` | `maxQueuedJobsPerProject` |
| `CONTRACTLENS_MAX_RUNNING_JOBS_PER_PROJECT` | `quotas.maxRunningJobsPerProject` |
| `CONTRACTLENS_MAX_STORAGE_BYTES_PER_PROJECT` | `quotas.maxStorageBytesPerProject` |
| `CONTRACTLENS_MAX_MODEL_CALLS_PER_DAY` | `quotas.maxModelCallsPerDay` |
| `CONTRACTLENS_MAX_SOLVER_MEMORY_MB` | `quotas.maxSolverMemoryMb` |
| `CONTRACTLENS_TLS_CERT_FILE` | `tls.certFile` |
| `CONTRACTLENS_TLS_KEY_FILE` | `tls.keyFile` |
| `CONTRACTLENS_TLS_TERMINATED_BY` | `tls.terminatedBy` |
| `CONTRACTLENS_LOG_FORMAT` | `telemetry.logFormat` |
| `CONTRACTLENS_LOG` | `telemetry.logLevel` |
| `CONTRACTLENS_OTLP_ENDPOINT` | `telemetry.otlpEndpoint` |
| `CONTRACTLENS_METRICS_BIND` | `telemetry.metricsBind` |
| `CONTRACTLENS_METRICS_TEXTFILE_DIR` | `telemetry.metricsTextfileDir` |

Read by the verifier and compiler rather than the configuration:

| Variable | Meaning |
|---|---|
| `CONTRACTLENS_SOLVER` | Solver command (`z3` in the images). Unset: every proof obligation is UNKNOWN |
| `CONTRACTLENS_PYTHON` | Interpreter for a `python:` solver runner (default `python3`) |
| `CONTRACTLENS_RUNTIME_WASM` | Path of the WASM runtime module used by compile jobs and bundle replay |
| `CONTRACTLENS_RUNTIME_SHA256` | Expected digest of that module (defaults to the digest pinned at build time) |

## Signals

| Signal | Effect |
|---|---|
| SIGTERM, SIGINT | Drain: `/ready` returns 503, open event streams end with an `end` event, workers stop claiming, running jobs (and a maintenance run in progress) get `drainTimeoutMs` to finish, and jobs are then released to the queue; the process exits 0. A second signal exits at once (130) |
| SIGHUP | Reload `auth.tokensFile` and `auth.oidc.jwksFile` |

The signing key and the AI worker token are read at startup: rotate them with a rolling
restart (see the [runbook](runbook.md)).
