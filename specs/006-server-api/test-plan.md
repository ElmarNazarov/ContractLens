# Test plan: REST API v1, jobs and governance

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `specs/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- In-process API tests in `crates/server/tests/api.rs` on the file store, and `postgres_backend_lifecycle` against PostgreSQL in CI; a skip prints `skipped:` and fails CI through `.github/scripts/no_skips.py`.
- OpenAPI regeneration and live-response checks in `crates/server/tests/openapi.rs`.
- Negative cases: cross-project access (404), self-approval, revoked versions, replayed idempotency keys with another body (409); missing information: absent tokens; denial: operators reading payloads.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-01 | acceptance | CL-T-01 | `crates/server/tests/api.rs`; `integrations/mcp/tests/test_tools.py` |
| CL-FR-10 | acceptance | CL-T-09 | `crates/server/tests/api.rs` |
| CL-FR-37 | acceptance | CL-T-33 | `crates/core/tests/semantics.rs`; `services/ai-worker/tests/test_worker.py`; `crates/server/tests/api.rs`; `crates/compile/tests/artifacts.rs` |
| CL-NFR-15 | gate / measurement | — | `crates/server/src/api.rs` |
| CL-NFR-16 | gate / measurement | — | `crates/server/src/worker.rs`; `crates/server/tests/api.rs` |
| CL-NFR-17 | gate / measurement | — | `crates/server/tests/api.rs`; `bench/cases/D3-drift-source-range-widened` |
| CL-T-01 | acceptance test | validates CL-FR-01 | `crates/server/tests/api.rs` |
| CL-T-09 | acceptance test | validates CL-FR-10, CL-FR-18 | `crates/server/tests/api.rs` |
| CL-T-33 | acceptance test | validates CL-FR-37, CL-FR-38 | `crates/server/tests/api.rs` |
| SD-04 | process gate | — | `scripts/gen-openapi.py`; `schemas/openapi.json`; `crates/server/tests/openapi.rs`; `scripts/spec/test_contract_compat.py` |

## Contracts

- REST API v1: `schemas/openapi.json` (RTM protocol `rest-api-v1`)
- Problem codes: spec §17.1
- Job and lease state: `crates/server/src/worker.rs`
