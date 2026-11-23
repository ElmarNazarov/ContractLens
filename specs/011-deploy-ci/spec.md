# 011-deploy-ci: Deployment and CI

## Scope

Local reference install via Docker Compose, team profile with PostgreSQL, Helm chart with NetworkPolicy, CI with lint, tests, e2e, benchmark and the SDD gate, plus backup/restore scripts.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-36 | CI integration — GitHub/GitLab contract drift/regression gate, signed/scoped webhook, no unapproved PR publish | covered |
| CL-FR-38 | Team and execution — OIDC, scoped jobs, quotas, isolated solver/WASM, Helm/recovery/backup | partial |
| CL-NFR-18 | ≥85% branch coverage target critical grammar/type/encoding/authority/security, property and differential mandatory | unmeasured |
| CL-NFR-20 | No unresolved critical/high applicable security issues, SBOM/license scan, signed artifacts | partial |
| CL-NFR-21 | Reference persistent team backup RPO≤15m/RTO≤2h measured restore, replay proof metadata | unmeasured |
| CL-NFR-22 | Clean install/runtime docs and compatibility matrix, exact flags/proof domain documented | covered |
| CL-T-32 | CI signed/scoped webhook dedup, unsafe/stale/unknown gate, no automatic publication (FR36) | covered |
| CL-T-34 | independent clean install, all certified profiles, release signatures, proof docs and demo (FR39) | partial |

## Known gaps

- CL-FR-38: OIDC (pinned JWKS) has no automated test against a real IdP; S3-compatible CAS is not implemented (CAS is a filesystem volume); restore was not timed.
- CL-NFR-18: Property and differential tests exist; branch coverage is not measured in CI yet.
- CL-NFR-20: No SBOM, license scan or dependency audit step in CI yet.
- CL-NFR-21: Backup and restore scripts exist; RPO/RTO were not measured.
- CL-T-34: Independent clean install and release signatures are owner steps.

Non-goals and decisions are recorded in `decisions.md`.
