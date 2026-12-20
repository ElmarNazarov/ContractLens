# Test plan: Obligations, SMT encoding and witness validation

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- Exhaustive finite-domain conformance of the encoder against the interpreter (`crates/verify/tests/verify.rs::encoder_conforms_to_interpreter_exhaustively`, `crates/verify/tests/conformance.rs`).
- Soundness regressions in `crates/verify/tests/soundness.rs` and the ContractLensBench negative controls (zero false PROVED, 100% replayed counterexamples).
- Negative cases: empty or contradictory domains, unsupported theories, solver timeout/unknown/malformed output; missing information: unmodeled constraints stay UNKNOWN; denial: weakening repairs need a domain reviewer and are never applied.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-18 | acceptance | CL-T-09, CL-T-18 | `examples/status-collision`; `bench/cases/C1-approved-equiv-3`; `bench/cases/C2-wrong-equiv-3` |
| CL-FR-19 | acceptance | CL-T-19 | `crates/verify/tests/verify.rs`; `crates/verify/tests/conformance.rs` |
| CL-FR-20 | acceptance | CL-T-20 | `crates/verify/tests/verify.rs`; `bench/cases/E2-empty-domain-0` |
| CL-FR-21 | acceptance | CL-T-15, CL-T-20, CL-T-22 | `crates/verify/tests/verify.rs`; `bench/results/results.json`; `crates/verify/tests/soundness.rs` |
| CL-FR-22 | acceptance | CL-T-14, CL-T-16, CL-T-21 | `crates/verify/tests/verify.rs`; `crates/verify/src/solver.rs` |
| CL-FR-23 | acceptance | CL-T-20, CL-T-22 | `crates/verify/tests/verify.rs`; `bench/cases/E1-concat-0`; `crates/verify/tests/soundness.rs` |
| CL-FR-25 | acceptance | CL-T-24 | `crates/verify/tests/verify.rs`; `examples/multi-hop`; `bench/cases/D2-chain-loss-0`; `crates/verify/tests/soundness.rs`; `crates/server/tests/api.rs` |
| CL-FR-27 | acceptance | CL-T-26 | `crates/verify/tests/verify.rs`; `crates/server/tests/api.rs` |
| CL-NFR-01 | gate / measurement | — | `crates/verify/src/obligations.rs`; `crates/verify/tests/verify.rs` |
| CL-NFR-03 | gate / measurement | — | `crates/verify/src/obligations.rs`; `bench/cases/B5-first-item-3`; `crates/verify/tests/soundness.rs`; `crates/server/tests/api.rs` |
| CL-T-14 | acceptance test | validates CL-FR-15, CL-FR-22 | `examples/serial-cardinality`; `bench/cases/B5-first-item-3` |
| CL-T-15 | acceptance test | validates CL-FR-16, CL-FR-21 | `crates/verify/tests/verify.rs`; `bench/cases/A2-enum-perm-3`; `crates/verify/tests/soundness.rs` |
| CL-T-16 | acceptance test | validates CL-FR-16, CL-FR-22 | `crates/verify/tests/verify.rs`; `crates/core/tests/semantics.rs`; `crates/verify/tests/soundness.rs` |
| CL-T-18 | acceptance test | validates CL-FR-18 | `bench/cases/C1-approved-equiv-3`; `bench/cases/C2-wrong-equiv-3` |
| CL-T-19 | acceptance test | validates CL-FR-19 | `crates/verify/tests/verify.rs`; `crates/verify/tests/conformance.rs` |
| CL-T-20 | acceptance test | validates CL-FR-20, CL-FR-21, CL-FR-23 | `crates/verify/tests/verify.rs`; `crates/verify/tests/soundness.rs` |
| CL-T-21 | acceptance test | validates CL-FR-22 | `crates/verify/tests/verify.rs`; `crates/verify/src/solver.rs` |
| CL-T-22 | acceptance test | validates CL-FR-21, CL-FR-23 | `crates/verify/tests/verify.rs`; `crates/verify/tests/soundness.rs` |
| CL-T-24 | acceptance test | validates CL-FR-25 | `crates/verify/tests/verify.rs`; `bench/cases/D2-chain-loss-0`; `crates/verify/tests/soundness.rs` |
| CL-T-26 | acceptance test | validates CL-FR-27 | `crates/verify/tests/verify.rs` |

Acceptance tests owned by another feature folder but required here: CL-T-09 (specs/006-server-api).

## Contracts

- Obligation and result model: `crates/verify/src/obligations.rs`
- SMT-LIB encoding and capability markers: `crates/verify/src/smt.rs`
- Solver supervision: `crates/verify/src/solver.rs`, ADR 0002
