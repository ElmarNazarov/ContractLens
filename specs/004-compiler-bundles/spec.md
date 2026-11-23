# 004-compiler-bundles: WASM runtime, wrappers and signed bundles

## Scope

Accepted mappings compile to an import-free WASM module executed under fuel and memory caps, plus Python and TypeScript wrappers; bundles are Ed25519-signed and verifiable offline.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-24 | Test generator — synthetic edge fixtures and roundtrip/invariant regression tests derived from rules/witness | covered |
| CL-FR-28 | WASM backend — compile certified DSL subset, deterministic ABI, fuel/memory limits, no external imports or secrets; interpreter parity tests | covered |
| CL-FR-29 | Python/TS adapter generation — typed stubs/wrappers generated from IR/runtime with tests, exact behavior and no live side effects | covered |
| CL-FR-30 | Contract bundle — schemas/spec/IR/obligations/status/witness/tests/artifacts hashes/manifest, import safe, verify offline | covered |
| CL-NFR-04 | Compiler/interpreter deterministic IR/artifact IDs with same versioned spec, schemas, compiler build and pinned target | covered |
| CL-NFR-09 | Runtime exact value/error parity interpreter vs WASM vs generated wrappers, 100% curated and property test corpora | covered |
| CL-NFR-10 | Reference compile target ≤10s small mapping excluding dependencies, cache/cold reported | unmeasured |
| CL-NFR-11 | Reference transform workload ≥10k 1KiB records/s Rust native batch, exact decimal and 20 fields, 8vCPU, publish WASM/wrapper separate metrics | unmeasured |
| CL-NFR-12 | No runtime network/model dependency for accepted compiled adapter and verification bundle cached | covered |
| CL-NFR-13 | CPU/memory/fuel/time/size cap and interrupt for solver/guest, graceful typed failure | covered |
| CL-T-23 | minimized valid witness becomes executable regression fixture with version (FR24) | covered |
| CL-T-27 | interpreter vs WASM exact parity and restricted guest network/memory/fuel (FR28) | covered |
| CL-T-28 | generated TS/Python wrappers parity+typed error, no live API calls (FR29) | covered |
| CL-T-29 | signed sanitized bundle import safe, tamper denied, offline verify without LLM (FR30) | covered |

## Known gaps

- CL-NFR-10: Compile time is reported per job but not benchmarked on reference hardware.
- CL-NFR-11: Throughput target (10k 1KiB records/s native) not measured.

Non-goals and decisions are recorded in `decisions.md`.
