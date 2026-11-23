# 006-server-api: REST API v1, jobs and governance

## Scope

Versioned REST API with problem+json errors, idempotency keys, cursor pagination, SSE job events, role-based access with separation of duties, approval revocation, audit export and leased background jobs.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-01 | Project/roles/policies — cross-project schema/mapping/result/download auth deny | covered |
| CL-FR-10 | Mapping registry — versioned editable spec, direction/mode, allowed loss, intended invariant, approval and schema revision | covered |
| CL-FR-37 | Data governance — PII sample classification, complement field control, retention/revoke/audit export, no leak | partial |
| CL-NFR-15 | API metadata p95 ≤500ms with 50 concurrent clients; 20 admitted small verification jobs cluster reference, fair queue | unmeasured |
| CL-NFR-16 | Worker restart recover≤5m, idempotent steps and no ambiguous proof commit, cleanup | partial |
| CL-NFR-17 | Source+mapping+proof scope digests and revocable approval; schema drift invalidates linked proof | covered |
| CL-T-01 | project isolation and revoke schema/obligation/download access (FR01) | covered |
| CL-T-09 | immutable mapping revision and loss policy approval; changing mode stale (FR10/18) | covered |
| CL-T-33 | PII/complement deny, cross-project access, solver cancellation/worker restore/quotas, retention (FR37/38) | partial |
| SD-04 | изменения public contracts соответствуют schemas; compatibility and regeneration tests. | covered |

## Known gaps

- CL-FR-37: Audit export and approval revocation exist; scheduled retention expiry of evidence (30d/7d/90d defaults) is not automated yet.
- CL-NFR-15: Latency under 50 concurrent clients not load-tested.
- CL-NFR-16: Leases (120 s) with heartbeat and retry are implemented; a crash/restart recovery test is not automated.
- CL-T-33: Worker restore and retention expiry are not tested automatically.

Non-goals and decisions are recorded in `decisions.md`.
