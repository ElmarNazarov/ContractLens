# 006-server-api: REST API v1, jobs and governance

## Scope

Versioned REST API with problem+json errors, idempotency keys, cursor pagination, SSE job events, role-based access with separation of duties, approval revocation, audit export and leased background jobs.

Governance surface (all project-scoped; non-members get 404, missing permission 403):

- Project settings and policy: `PATCH /v1/projects/{id}` (`aiConsent` "off" | "local" | "external", legacy booleans mapped; `allowSelfApproval`, Owner only) and `GET`/`PUT /v1/projects/{id}/policy` (Owner or Admin; `requireVerified`, `strictGate`, `requireSignature`, `retention`, `domainReviewers`, Owner only). Every change is a new policy version with a sha256 hash, kept in `/policy/versions` and audited with old and new values. Jobs and bundles record `policyVersion` and `policyHash`.
- Approval requests (`compile-unverified`, `bundle-unverified`, `loss-acceptance`): bound to the target's digest, expiring, idempotent request, approve and deny. An expired, denied or foreign request never authorizes.
- Domain review of contract weakenings: `approve_mapping` compares a revision with the mapping's latest approved version (`contractlens_core::weakening::diff`). A revision that weakens the contract needs a domain reviewer other than its author, or an approved `loss-acceptance` request; the weakenings are stored on the version and in the audit record. `lossPolicy.reviewer` authorizes nothing.
- Annotation sets per schema revision (submit, approve with separation of duties, revoke), applied when mappings are type-checked; a review marks dependent proofs and bundles stale.
- Approved external references (`$ref` allowlist: uri, sha256, text in the content store); schema revisions record `sourceUri`, `namespace`, `limits`, `importerVersion`, `csvInfer` and the `approvedRefs` they used. `plugin:` formats return UNSUPPORTED (no plugin installation over REST).
- Staleness of results: compile artifacts and bundles report `stale`, `staleReason` and `unverified`, derived from the linked verification job; downloads carry `X-ContractLens-Stale` and `X-ContractLens-Unverified`.
- Console lists: project jobs (`?kind=&state=`), drift checks, webhook deliveries (Manage), bundles of a mapping version.
- Native GitLab webhooks (`auth: gitlab-token` bindings; see SECURITY.md for the weaker replay protection).

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-01 | Project/roles/policies — cross-project schema/mapping/result/download auth deny | verified |
| CL-FR-10 | Mapping registry — versioned editable spec, direction/mode, allowed loss, intended invariant, approval and schema revision | verified |
| CL-FR-37 | Data governance — PII sample classification, complement field control, retention/revoke/audit export, no leak | implemented |
| CL-NFR-15 | API metadata p95 ≤500ms with 50 concurrent clients; 20 admitted small verification jobs cluster reference, fair queue | implemented (unmeasured) |
| CL-NFR-16 | Worker restart recover≤5m, idempotent steps and no ambiguous proof commit, cleanup | implemented |
| CL-NFR-17 | Source+mapping+proof scope digests and revocable approval; schema drift invalidates linked proof | verified |
| CL-T-01 | project isolation and revoke schema/obligation/download access (FR01) | verified |
| CL-T-09 | immutable mapping revision and loss policy approval; changing mode stale (FR10/18) | verified |
| CL-T-33 | PII/complement deny, cross-project access, solver cancellation/worker restore/quotas, retention (FR37/38) | implemented |
| SD-04 | изменения public contracts соответствуют schemas; compatibility and regeneration tests. | implemented |

## Known gaps

- CL-FR-37: Expired or deleted data stays in backups until they rotate out; the time until it is gone everywhere depends on the operator's backup rotation.
- CL-NFR-15: p95 17.6 ms over 85,793 requests with 50 clients and 20 running jobs, no errors, fair queue. Measured on a machine that is not the reference one (7 vCPU, 5 GiB container), so the result is not certified; see bench/perf/results.
- CL-NFR-16: Worker crash recovery is tested in one process; killing a worker container of a running stack is not automated.
- CL-T-33: Worker recovery is tested in one process, not by killing a container of a running stack.
- SD-04: The previous release's contracts are not compared automatically for breaking changes: v1 stays additive by review of the schemas/ diff.

Non-goals and decisions are recorded in `decisions.md`.
