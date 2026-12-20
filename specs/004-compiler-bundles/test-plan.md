# Test plan: WASM backend, adapter wrappers and contract bundles

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- Differential tests interpreter vs WASM vs generated Python/TS wrappers in `crates/compile/tests/artifacts.rs` and `scripts/e2e.sh`; CI creates the wasmtime venv before `cargo test` (`CONTRACTLENS_TEST_PYTHON`) and fails when node, python or wasmtime is missing: the `skipping:` lines fail `.github/scripts/no_skips.py`.
- Sandbox limits (fuel, memory, imports, oversized results) and bundle tamper tests.
- Negative cases: lying or import-bearing modules, tampered manifests and files, expired lens snapshots; missing information: absent complement; denial: untrusted signing keys.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-24 | acceptance | CL-T-23 | `crates/compile/tests/artifacts.rs`; `scripts/e2e.sh`; `crates/cli/tests/witness_fixtures.rs` |
| CL-FR-28 | acceptance | CL-T-27 | `crates/compile/tests/artifacts.rs`; `crates/compile/src/runtime.rs` |
| CL-FR-29 | acceptance | CL-T-28 | `scripts/e2e.sh`; `crates/compile/tests/artifacts.rs`; `crates/compile/src/runtime.rs` |
| CL-FR-30 | acceptance | CL-T-29 | `crates/compile/tests/artifacts.rs`; `crates/compile/src/zipfile.rs`; `scripts/e2e.sh` |
| CL-NFR-04 | gate / measurement | — | `crates/compile/tests/artifacts.rs`; `scripts/e2e.sh` |
| CL-NFR-09 | gate / measurement | — | `crates/compile/tests/artifacts.rs`; `scripts/e2e.sh`; `crates/compile/src/runtime.rs` |
| CL-NFR-10 | gate / measurement | — | `crates/server/src/worker.rs` |
| CL-NFR-11 | gate / measurement | — | `crates/core/src/interp.rs` |
| CL-NFR-12 | gate / measurement | — | `crates/compile/tests/artifacts.rs`; `scripts/e2e.sh` |
| CL-NFR-13 | gate / measurement | — | `crates/compile/tests/artifacts.rs`; `crates/server/tests/api.rs`; `crates/compile/src/runtime.rs` |
| CL-T-23 | acceptance test | validates CL-FR-24 | `scripts/e2e.sh`; `crates/cli/tests/witness_fixtures.rs` |
| CL-T-27 | acceptance test | validates CL-FR-28 | `crates/compile/tests/artifacts.rs`; `crates/compile/src/runtime.rs` |
| CL-T-28 | acceptance test | validates CL-FR-29 | `scripts/e2e.sh`; `crates/compile/tests/artifacts.rs` |
| CL-T-29 | acceptance test | validates CL-FR-30 | `crates/compile/tests/artifacts.rs`; `scripts/e2e.sh` |

## Contracts

- Bundle manifest v1: `crates/compile/src/bundle.rs` (RTM protocol `bundle-manifest-v1`)
- WASM runtime ABI: `crates/wasm-runtime/src/lib.rs` (RTM protocol `wasm-runtime-abi`)
- Wrapper templates: `crates/compile/src/wrappers.rs`
