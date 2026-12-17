# Tasks: Command line interface

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-31 | CL-FR-31 | `scripts/e2e.sh`; `crates/server/tests/api.rs::lifecycle_verify_compile_bundle`; `sdk/python/tests/test_sdk.py::test_sdk_lifecycle`; `sdk/typescript/test/sdk.test.mjs` |
| Shared staleness rule (semantics, compiler, solver) for gate and compile | CL-FR-31 | `crates/cli/tests/staleness.rs`; `crates/server/tests/openapi.rs::stale_view_matches_the_document` |
| Only validated witnesses shown | CL-FR-31 | `crates/cli/tests/counterexample.rs` |
| plan, --domain profiles, generate python, no-solver exit 5, doctor checks, --report, documented commands | CL-FR-31 | `crates/cli/tests/surface.rs` |
| Cancellation 128+n, no partial result, solver children killed | CL-FR-31 | `crates/cli/tests/cancel.rs` (Linux) |
| CI gate templates (GitLab, reusable GitHub workflow) with report artifacts | CL-FR-31 | `deploy/ci/test-templates.sh` |
