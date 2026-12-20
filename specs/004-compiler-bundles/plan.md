# Plan: WASM runtime, wrappers and signed bundles

- `crates/wasm-runtime` (interpreter compiled to wasm32), `crates/compile` (`host.rs` sandbox, `wrappers.rs`, `bundle.rs`)
- Differential self-test against the interpreter on every compile
- `crates/compile/src/abi.rs` (ABI version, exports, error catalog), `corpus.rs` (edge and mutation
  corpus, backend cases shared by `run_tests`, the package tests and the parity harness)
- Wasmtime host (ADR-0003); typed `HostError` and `PatchError` mapped to `RESOURCE_LIMIT`/`UNSUPPORTED`
- Bundle manifest v1 with JSON Schema, toolchain-aware replay, signer trust reporting
- `contractlens fixtures generate`, fixture kinds and IR pins; `contractlens-bench --runtime-parity`
  and `--compile`
