# Tasks: REST API v1, jobs and governance

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-01 | CL-FR-01 | `crates/server/tests/api.rs::team_mode_auth_roles_and_isolation`; `integrations/mcp/tests/test_tools.py::test_resource_rejects_cross_project` |
| Implement and test CL-FR-10 | CL-FR-10 | `crates/server/tests/api.rs::lifecycle_verify_compile_bundle` |
| Implement and test CL-FR-37 | CL-FR-37 | `crates/core/tests/semantics.rs::complement_is_denied_by_default_and_pii_needs_approval`; `services/ai-worker/tests/test_worker.py::test_redaction_drops_pii_defaults_and_secrets`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle` |
| Implement and test CL-NFR-15 | CL-NFR-15 | `crates/server/src/api.rs` |
| Implement and test CL-NFR-16 | CL-NFR-16 | `crates/server/src/worker.rs`; `crates/server/tests/api.rs::idempotency_pagination_and_cancel` |
| Implement and test CL-NFR-17 | CL-NFR-17 | `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `bench/cases/D3-drift-source-range-widened` |
| Implement and test CL-T-01 | CL-T-01 | `crates/server/tests/api.rs::team_mode_auth_roles_and_isolation`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle` |
| Implement and test CL-T-09 | CL-T-09 | `crates/server/tests/api.rs::lifecycle_verify_compile_bundle` |
| Implement and test CL-T-33 | CL-T-33 | `crates/server/tests/api.rs::idempotency_pagination_and_cancel`; `crates/server/tests/api.rs::team_mode_auth_roles_and_isolation` |
| Implement and test SD-04 | SD-04 | `scripts/gen-openapi.py`; `schemas/openapi.json` |
