# Test plan: Schema import

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- Importer fixtures in `crates/import/tests/importers.rs` and regressions in `crates/import/tests/regressions.rs`, one positive and one negative fixture per format.
- Bounded fuzz/property tests in `crates/import/tests/fuzz_parsers.rs` mutate seed schemas of every format and assert no panic and typed limit errors.
- Negative cases: remote `$ref` without a pin, recursive and oversized schemas, malicious SQL (never executed), unknown keywords and annotation terms (retained, not dropped); missing information: undeclared types, missing scale; denial: unapproved remote refs.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-02 | acceptance | CL-T-02 | `crates/import/tests/importers.rs`; `crates/server/tests/api.rs`; `crates/import/tests/regressions.rs` |
| CL-FR-03 | acceptance | CL-T-03 | `crates/import/tests/importers.rs`; `crates/import/tests/regressions.rs`; `crates/verify/tests/soundness.rs` |
| CL-FR-04 | acceptance | CL-T-04 | `crates/import/tests/importers.rs`; `crates/import/tests/regressions.rs` |
| CL-FR-05 | acceptance | CL-T-05 | `crates/import/tests/importers.rs`; `crates/import/tests/regressions.rs` |
| CL-FR-06 | acceptance | CL-T-06 | `crates/import/tests/importers.rs`; `examples/odata-mock`; `crates/import/tests/regressions.rs` |
| CL-FR-26 | acceptance | CL-T-25 | `crates/import/tests/importers.rs`; `bench/cases/D3-drift-source-enum-widened`; `crates/server/tests/api.rs`; `crates/cli/tests/drift.rs`; `crates/import/tests/regressions.rs` |
| CL-NFR-02 | gate / measurement | — | `crates/import/tests/importers.rs`; `crates/core/src/schema.rs` |
| CL-T-02 | acceptance test | validates CL-FR-02 | `crates/import/tests/importers.rs`; `crates/import/tests/regressions.rs` |
| CL-T-03 | acceptance test | validates CL-FR-03 | `crates/import/tests/importers.rs`; `crates/import/tests/regressions.rs` |
| CL-T-04 | acceptance test | validates CL-FR-04 | `crates/import/tests/importers.rs`; `crates/import/tests/regressions.rs` |
| CL-T-05 | acceptance test | validates CL-FR-05 | `crates/import/tests/importers.rs`; `crates/import/tests/regressions.rs` |
| CL-T-06 | acceptance test | validates CL-FR-06 | `crates/import/tests/importers.rs`; `crates/import/tests/regressions.rs` |
| CL-T-25 | acceptance test | validates CL-FR-26 | `crates/import/tests/importers.rs`; `crates/server/tests/api.rs`; `crates/cli/tests/drift.rs`; `crates/import/tests/regressions.rs` |

## Contracts

- SchemaIR: `crates/core/src/schema.rs`
- Importer entry points: `crates/import/src/lib.rs`
- Drift report: `crates/import/src/drift.rs`
