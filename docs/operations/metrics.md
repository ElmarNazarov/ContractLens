# Metrics

`GET /metrics` returns the Prometheus text format. On the API port it answers instance
operators only; with `telemetry.metricsBind` a separate listener serves it without
authentication for an in-cluster scraper (Helm: `metrics.enabled`, scrape peers in
`metrics.from`). Each process exposes its own counters: scrape API and worker pods
individually. The store-derived gauges (`contractlens_jobs`, `contractlens_queue_depth`) are
the same in every process.

Labels are bounded: every label takes values from a fixed list (anything else is reported as
`other`), routes are templates such as `/v1/projects/{id}` (never concrete paths), and a family
holds at most 512 series. Metrics never carry project names or ids, schema text, sample or
witness values, principals or tokens.

## Families

| Metric | Type | Labels | Meaning |
|---|---|---|---|
| `contractlens_http_requests_total` | counter | `route`, `method`, `status` | HTTP requests by route template |
| `contractlens_http_request_duration_seconds` | histogram | `route` | Request latency |
| `contractlens_jobs` | gauge | `kind`, `state` | Jobs in the metadata store (from the store at scrape time) |
| `contractlens_queue_depth` | gauge | | Jobs waiting to be claimed |
| `contractlens_job_duration_seconds` | histogram | `kind`, `outcome` | Duration of job runs; `outcome` is `succeeded`, `failed`, `cancelled`, `released` (drained) or `lost` (lease taken over) |
| `contractlens_obligations_total` | counter | `status` | Proof obligations decided: `PROVED`, `COUNTEREXAMPLE`, `UNKNOWN`, `NOT_APPLICABLE`, `INVALID_DOMAIN` |
| `contractlens_solver_duration_seconds` | histogram | | Time per obligation (solver and witness replay) |
| `contractlens_solver_timeouts_total` | counter | | Obligations left UNKNOWN because the solver hit its time limit |
| `contractlens_witnesses_total` | counter | `validated` | Counterexample witnesses, by whether the reference interpreter replayed them (`false` should stay 0: unreplayed witnesses are never shown as violations) |
| `contractlens_lease_expired_total` | counter | | Jobs claimed again after their worker's lease lapsed (crashed or stuck workers) |
| `contractlens_jobs_released_total` | counter | | Running jobs handed back to the queue by a draining worker |
| `contractlens_stale_results_total` | counter | | Verification results invalidated by drift checks |
| `contractlens_artifact_bytes_total` | counter | `target` | Bytes of compiled artifacts stored (`wasm`, `python`, `typescript`) |
| `contractlens_provider_calls_total` | counter | `outcome` | Model-provider calls: `ok`, `error`, `denied` (no consent), `budget` (daily quota spent) |
| `contractlens_quota_rejections_total` | counter | `quota` | Requests refused by a quota: `queued_jobs`, `storage_bytes`, `model_calls`, `profile` |
| `contractlens_webhook_rejections_total` | counter | `reason` | Webhook deliveries refused: `signature`, `stale`, `replay`, `unbound`, `format` |
| `contractlens_retention_purged_total` | counter | `class` | Objects removed by retention, by retention class |
| `contractlens_cas_bytes` | gauge | | Bytes in the local content-addressed store (measured at most once a minute) |
| `contractlens_draining` | gauge | | 1 while this process drains after SIGTERM |

From `*.prom` files in `telemetry.metricsTextfileDir` (written by the backup tooling); other
metrics in those files are ignored:

| Metric | Type | Meaning |
|---|---|---|
| `contractlens_backup_last_success_timestamp_seconds` | gauge | Unix time of the last successful backup |
| `contractlens_backup_duration_seconds` | gauge | Duration of the last backup |
| `contractlens_backup_bytes` | gauge | Size of the last backup |
| `contractlens_restore_drill_last_success_timestamp_seconds` | gauge | Unix time of the last successful restore check |

## Traces and logs

With `telemetry.otlpEndpoint` set, every request and every job run becomes a span (OTLP/HTTP
JSON to `<endpoint>/v1/traces`). Responses carry a `traceparent` header; jobs continue the trace
of the request that created them. Log lines (JSON in team mode) carry `request_id`, `trace_id`
and, where they apply, `job_id` and `project_id`; problem responses carry the same request id
as `requestId` and in the `x-request-id` header, so a user report can be matched with the logs.
