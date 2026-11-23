# Tasks: WASM runtime, wrappers and signed bundles

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-24 | CL-FR-24 | `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `scripts/e2e.sh` |
| Implement and test CL-FR-28 | CL-FR-28 | `crates/compile/tests/artifacts.rs::wasm_matches_interpreter`; `crates/compile/tests/artifacts.rs::sandbox_limits_and_blob_checks` |
| Implement and test CL-FR-29 | CL-FR-29 | `scripts/e2e.sh` |
| Implement and test CL-FR-30 | CL-FR-30 | `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `crates/compile/src/zipfile.rs::roundtrip_and_crc`; `scripts/e2e.sh` |
| Implement and test CL-NFR-04 | CL-NFR-04 | `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `scripts/e2e.sh` |
| Implement and test CL-NFR-09 | CL-NFR-09 | `crates/compile/tests/artifacts.rs::wasm_matches_interpreter`; `scripts/e2e.sh` |
| Implement and test CL-NFR-10 | CL-NFR-10 | `crates/server/src/worker.rs` |
| Implement and test CL-NFR-11 | CL-NFR-11 | `crates/core/src/interp.rs` |
| Implement and test CL-NFR-12 | CL-NFR-12 | `crates/compile/tests/artifacts.rs::sandbox_limits_and_blob_checks`; `scripts/e2e.sh` |
| Implement and test CL-NFR-13 | CL-NFR-13 | `crates/compile/tests/artifacts.rs::sandbox_limits_and_blob_checks`; `crates/server/tests/api.rs::idempotency_pagination_and_cancel` |
| Implement and test CL-T-23 | CL-T-23 | `scripts/e2e.sh` |
| Implement and test CL-T-27 | CL-T-27 | `crates/compile/tests/artifacts.rs::wasm_matches_interpreter`; `crates/compile/tests/artifacts.rs::sandbox_limits_and_blob_checks` |
| Implement and test CL-T-28 | CL-T-28 | `scripts/e2e.sh` |
| Implement and test CL-T-29 | CL-T-29 | `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `scripts/e2e.sh` |
