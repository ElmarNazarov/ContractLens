# Tasks: Python and TypeScript SDKs

| Task | Requirement | Verification |
|---|---|---|
| Operation set, logical versions, proof scope | CL-FR-31 | `sdk/python/tests/test_sdk.py::test_sdk_operation_set`; `sdk/python/tests/test_sdk.py::test_job_result_exposes_logical_versions_and_scope`; `sdk/typescript/test/sdk.test.mjs` |
| Stale results are never proved | CL-FR-31 | `sdk/python/tests/test_sdk.py::test_stale_results_are_never_proved`; `sdk/typescript/test/sdk.test.mjs` |
| Validated against OpenAPI | CL-FR-31 | `sdk/python/tests/test_openapi_conformance.py`; `sdk/typescript/test/openapi.test.mjs` |
| Same auth scopes as REST | CL-T-30 | `sdk/python/tests/test_sdk.py::test_team_tokens_scope_projects`; `scripts/conformance.py` |
