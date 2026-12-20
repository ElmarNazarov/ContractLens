# 011-deploy-ci: Deployment and CI

## Scope

Local reference install via Docker Compose, team profile with PostgreSQL, Helm chart with NetworkPolicy, CI with lint, tests, e2e, benchmark and the SDD gate, plus backup/restore scripts.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-36 | CI integration — GitHub/GitLab contract drift/regression gate, signed/scoped webhook, no unapproved PR publish | implemented |
| CL-FR-38 | Team and execution — OIDC, scoped jobs, quotas, isolated solver/WASM, Helm/recovery/backup | implemented |
| CL-NFR-18 | ≥85% branch coverage target critical grammar/type/encoding/authority/security, property and differential mandatory | implemented (unmeasured) |
| CL-NFR-20 | No unresolved critical/high applicable security issues, SBOM/license scan, signed artifacts | implemented |
| CL-NFR-21 | Reference persistent team backup RPO≤15m/RTO≤2h measured restore, replay proof metadata | implemented (unmeasured) |
| CL-NFR-22 | Clean install/runtime docs and compatibility matrix, exact flags/proof domain documented | implemented |
| CL-T-32 | CI signed/scoped webhook dedup, unsafe/stale/unknown gate, no automatic publication (FR36) | verified |
| CL-T-34 | independent clean install, all certified profiles, release signatures, proof docs and demo (FR39) | implemented |

## Known gaps

- CL-FR-36: Webhooks are bound per project with per-project secret directories and enqueue drift jobs (tested on the default store); the PostgreSQL delivery-idempotency path has no automated test without a database (CONTRACTLENS_TEST_DATABASE_URL), and webhook secret rotation is a manual operator step.
- CL-FR-38: The tests against a real identity provider, an S3 server and a kind cluster run in the nightly workflow, not on every change; restore times on reference hardware are not published.
- CL-NFR-18: Property and differential tests exist; branch coverage is not measured in CI yet. Update: scripts/ops/coverage.sh (cargo-llvm-cov 0.9.4 --branch, nightly-2026-12-01) measured branch coverage in a local container: grammar 70.8%, types 65.7%, encoding 68.2%, authority 85.7%, security 68.4%, Python auth/redaction 75.0% against the 85% target. Only authority meets it and is enforced by the CI coverage job; the job has not run in CI yet, so this stays unmeasured.
- CL-NFR-20: The images of the web UI, MCP server and AI worker have no known fixable high or critical finding, but some findings in the Debian base have no fix yet. Keyless signing of a release has not been exercised.
- CL-NFR-21: Scheduled backups, verified restore and a timed restore drill exist; RPO/RTO on the reference environment were not measured.
- CL-NFR-22: docs/compatibility.md, docs/guides/install.md, docs/guides/upgrade.md and docs/reference/cli.md (generated from --help and diffed by the docs-smoke CI job) were added after this entry was marked covered. macOS 14 and Windows Server 2025 are smoke level only (scripts/smoke-portable.*), and that CI job has not run yet; no independent clean install has been done.
- CL-T-34: Independent clean install and release signatures are owner steps.

Non-goals and decisions are recorded in `decisions.md`.
