# Observability (Prometheus rules, scrape config, Grafana dashboard)

Reference monitoring for a ContractLens team stack (spec §6, §11, §13, §17.3; CL-FR-38, CL-NFR-14).

| File | Purpose |
|---|---|
| `metrics.json` | The metric contract: names, types, bounded labels, forbidden labels, alert topics. The server exporter and everything in this folder must agree with it. |
| `prometheus.yml` | Scrape config for the API, worker and backup textfile targets. |
| `alerts.yml` | Alert rules. Each rule has a `severity` and a `topic` label. |
| `alerts_test.yml` | `promtool test rules` unit tests for the alerts. |
| `dashboards/contractlens-overview.json` | Grafana dashboard (import it, then pick the Prometheus data source). |
| `check_contract.py` | Checks that rules and dashboards use only contract metrics and labels (CI job `deploy`). |

## Privacy rules for metrics

Labels are bounded enums: route templates, job kind and state, obligation status, artifact target,
provider outcome, retention class. Metrics never carry project, mapping, field, job or user
identifiers, schema text, sample values or tokens (spec §11). `check_contract.py` rejects a contract
that declares such a label, and a rule or panel that filters or groups by an undeclared label.

## Alert topics

| Topic | Spec | Alerts |
|---|---|---|
| backlog | §17.3 | ContractLensQueueBacklog |
| lease-expiry | §17.3 | ContractLensLeaseExpiries |
| worker-leak | §13 | ContractLensWorkerLeak |
| resource-limits | §17.3 | ContractLensJobFailureRate, ContractLensApiErrors, ContractLensApiLatency |
| proof-integrity | §8.2 | ContractLensInvalidWitness (P0: a witness failed interpreter replay) |
| solver-timeouts | §13 | ContractLensSolverTimeoutRate, ContractLensSolverSlow |
| stale-artifacts | §13 | ContractLensStaleResults |
| provider-failures | §17.3 | ContractLensProviderFailures |
| cleanup | §17.3 | ContractLensCasGrowth |
| backup | §17.3 | ContractLensBackupStale, ContractLensBackupMissing |
| data-gap | §17.3 | ContractLensTargetDown, ContractLensMetricsAbsent |

Thresholds are reference defaults for the team profile. Change them per deployment in a reviewed
change, and keep `alerts_test.yml` in step.

## Checks

```sh
docker run --rm -v "$PWD/deploy/observability:/w:ro" -w /w --entrypoint promtool prom/prometheus:v3.17.0 check rules alerts.yml
docker run --rm -v "$PWD/deploy/observability:/w:ro" -w /w --entrypoint promtool prom/prometheus:v3.17.0 test rules alerts_test.yml
docker run --rm -v "$PWD/deploy/observability:/w:ro" -w /w --entrypoint promtool prom/prometheus:v3.17.0 check config prometheus.yml
python deploy/observability/check_contract.py
```

## Open points

- The metrics listener address (`9464` in `prometheus.yml`) is a placeholder. Use the metrics bind
  address that the server and Helm chart expose. That listener is separate from the public API.
- The Helm `ServiceMonitor` and `PrometheusRule` objects live in the chart (`deploy/helm`). They should
  load `alerts.yml` and not keep a second copy of it.
- Whether the server really exports these metrics is checked by the server tests, not here. This folder
  only checks that the rules and dashboards match the contract.
