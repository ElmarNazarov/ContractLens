# Test plan: Canonical types, mapping DSL, type checker, IR and interpreter

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `specs/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- Unit tests next to the code (`crates/core/src/*.rs`) for the parser limits, decimal arithmetic and interpreter equality; integration tests in `crates/core/tests/semantics.rs`, `soundness.rs` and `bounded_ops.rs`.
- Bounded fuzz/property tests in `crates/core/tests/fuzz_parsers.rs` feed generated and mutated DSL and YAML text to the parsers and assert no panic and typed diagnostics within the limits.
- Negative cases: shell/network ops, oversized or deeply nested DSL, implicit narrowing, unit and currency mismatches, literals beyond scale or range; missing information: missing vs null vs empty string; denial: complement without approval.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-07 | acceptance | CL-T-07 | `crates/core/tests/semantics.rs`; `crates/core/src/decimal.rs`; `crates/core/tests/soundness.rs`; `crates/import/tests/types.rs`; `crates/cli/tests/import_types.rs` |
| CL-FR-08 | acceptance | CL-T-08 | `crates/cli/src/project.rs`; `examples/decimal-units`; `crates/core/tests/soundness.rs` |
| CL-FR-11 | acceptance | CL-T-10 | `crates/core/src/dsl.rs`; `crates/core/src/srcmap.rs` |
| CL-FR-12 | acceptance | CL-T-11 | `crates/core/tests/semantics.rs`; `crates/core/tests/soundness.rs` |
| CL-FR-13 | acceptance | CL-T-12 | `crates/core/tests/semantics.rs`; `crates/core/src/interp.rs`; `scripts/e2e.sh`; `crates/core/tests/soundness.rs` |
| CL-FR-14 | acceptance | CL-T-13 | `crates/core/tests/semantics.rs`; `crates/core/src/decimal.rs`; `crates/verify/tests/verify.rs`; `bench/cases/B4-inexact-1`; `crates/core/tests/soundness.rs`; `crates/verify/tests/soundness.rs` |
| CL-FR-15 | acceptance | CL-T-14 | `crates/verify/tests/verify.rs`; `examples/serial-cardinality`; `bench/cases/B5-first-item-3`; `crates/core/tests/bounded_ops.rs` |
| CL-FR-16 | acceptance | CL-T-15, CL-T-16 | `crates/core/tests/semantics.rs`; `crates/verify/tests/soundness.rs` |
| CL-FR-17 | acceptance | CL-T-17 | `crates/core/tests/semantics.rs`; `crates/verify/tests/verify.rs`; `crates/core/tests/soundness.rs`; `crates/compile/tests/artifacts.rs` |
| CL-NFR-07 | gate / measurement | — | `crates/core/src/dsl.rs` |
| CL-T-07 | acceptance test | validates CL-FR-07 | `crates/core/tests/semantics.rs`; `crates/core/tests/soundness.rs` |
| CL-T-10 | acceptance test | validates CL-FR-11 | `crates/core/src/dsl.rs` |
| CL-T-11 | acceptance test | validates CL-FR-12 | `crates/core/tests/semantics.rs`; `crates/core/tests/soundness.rs` |
| CL-T-12 | acceptance test | validates CL-FR-13 | `crates/core/tests/semantics.rs` |
| CL-T-13 | acceptance test | validates CL-FR-14 | `crates/core/tests/semantics.rs`; `crates/verify/tests/verify.rs`; `crates/core/tests/soundness.rs` |
| CL-T-17 | acceptance test | validates CL-FR-17 | `crates/core/tests/semantics.rs`; `crates/verify/tests/verify.rs`; `crates/core/tests/soundness.rs`; `crates/compile/tests/artifacts.rs` |

Acceptance tests owned by another feature folder but required here: CL-T-08 (specs/008-ai-provider), CL-T-14 (specs/003-verifier), CL-T-15 (specs/003-verifier), CL-T-16 (specs/003-verifier).

## Contracts

- DSL grammar and limits: `crates/core/src/dsl.rs`, `crates/core/src/limits.rs`
- TransformIR: `crates/core/src/ir.rs`
- Diagnostics and error codes: `crates/core/src/diag.rs`
- Reference interpreter semantics: `crates/core/src/interp.rs`
