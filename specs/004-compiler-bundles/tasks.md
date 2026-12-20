# Tasks: WASM runtime, wrappers and signed bundles

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-24 | CL-FR-24 | `crates/cli/tests/witness_fixtures.rs::generated_edge_fixtures_cover_bounds_and_enums`; `crates/cli/tests/witness_fixtures.rs::roundtrip_fixture_detects_broken_inverse`; `crates/cli/tests/witness_fixtures.rs::stale_fixture_file_is_reported`; `scripts/e2e.sh` |
| Implement and test CL-FR-28 | CL-FR-28 | `crates/compile/tests/artifacts.rs::wasm_matches_interpreter`; `crates/compile/tests/artifacts.rs::sandbox_limits_and_blob_checks`; `crates/compile/tests/artifacts.rs::wasm_matches_interpreter_on_invalid_and_utf8_inputs`; `crates/compile/tests/artifacts.rs::lens_abi_matches_interpreter`; `crates/compile/tests/artifacts.rs::abi_version_checked`; `crates/cli/tests/compile.rs::compile_records_differential_and_refuses_mismatch` |
| Implement and test CL-FR-29 | CL-FR-29 | `crates/compile/tests/wrapper_parity.rs::python_and_ts_match_interpreter_on_corpus`; `crates/compile/tests/wrapper_parity.rs::generated_request_builders_agree`; `crates/compile/tests/artifacts.rs::unverified_build_is_labelled`; `scripts/e2e.sh` |
| Implement and test CL-FR-30 | CL-FR-30 | `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `crates/compile/src/zipfile.rs::roundtrip_and_crc`; `crates/cli/tests/bundle.rs::manifest_v1_has_all_sections`; `crates/cli/tests/bundle.rs::replay_flags_version_and_artifact_mismatch`; `crates/cli/tests/bundle.rs::bundle_contains_no_sample_canary`; `scripts/e2e.sh` |
| Implement and test CL-NFR-04 | CL-NFR-04 | `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `crates/cli/tests/compile.rs::compile_output_is_byte_identical`; `scripts/e2e.sh` |
| Implement and test CL-NFR-09 | CL-NFR-09 | `crates/compile/tests/artifacts.rs::wasm_matches_interpreter`; `scripts/e2e.sh` |
| Implement and test CL-NFR-10 | CL-NFR-10 | `crates/server/src/worker.rs` |
| Implement and test CL-NFR-11 | CL-NFR-11 | `crates/core/src/interp.rs` |
| Implement and test CL-NFR-12 | CL-NFR-12 | `crates/compile/tests/artifacts.rs::sandbox_limits_and_blob_checks`; `crates/compile/tests/artifacts.rs::import_bearing_artifact_is_refused`; `crates/compile/tests/artifacts.rs::generated_imports_are_allowlisted`; `scripts/e2e.sh` |
| Implement and test CL-NFR-13 | CL-NFR-13 | `crates/compile/tests/artifacts.rs::sandbox_limits_and_blob_checks`; `crates/compile/tests/artifacts.rs::limits_fail_with_same_typed_code_in_all_hosts`; `crates/compile/tests/artifacts.rs::guest_memory_growth_beyond_limit_fails`; `crates/compile/tests/artifacts.rs::oversized_ir_is_typed_unsupported`; `crates/server/tests/api.rs::idempotency_pagination_and_cancel` |
| Implement and test CL-T-23 | CL-T-23 | `scripts/e2e.sh` |
| Implement and test CL-T-27 | CL-T-27 | `crates/compile/tests/artifacts.rs::wasm_matches_interpreter`; `crates/compile/tests/artifacts.rs::sandbox_limits_and_blob_checks` |
| Implement and test CL-T-28 | CL-T-28 | `scripts/e2e.sh` |
| Implement and test CL-T-29 | CL-T-29 | `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `scripts/e2e.sh` |
