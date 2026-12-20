# ContractLensBench

220 labelled mapping cases for checking the verifier against ground truth fixed by construction
(spec §12). `generate.py` writes the cases deterministically; labels describe the structure of each
case (for example "two enum values map to one target value while the source enum is preserved"),
never the output of ContractLens.

## Core groups: 100 cases, JSON Schema on both sides

| Group | Cases | What it checks |
|---|---|---|
| valid | 30 | renames, enum permutations, widening, exact cents: must be `verified` |
| counterexample | 35 | enum merges, overflow, narrowing, inexact decimals, lost list items, combined inputs |
| lens_or_approved_loss | 15 | approved equivalences, wrong equivalences, lens laws, invalid complements |
| drift_multihop | 10 | lossy hops in a chain, schema drift with the expected CI exit code |
| unsupported_empty | 10 | outside the fragment (UNKNOWN, never PROVED), contradictory domains |

## Schema format groups: 120 cases

The same groups and proportions for every other supported importer: OpenAPI 3, GraphQL SDL, PostgreSQL
DDL, MySQL DDL, OData CSDL and typed CSV, 20 cases each. The format describes the source, the target,
the middle schema of a chain or the drifting schema; JSON Schema is the other side.

| Group | IDs | Per format | Total | What it checks |
|---|---|---|---|---|
| formats_valid | F1 | 6 | 36 | bijective rename with an enum permutation, the exact native integer range, decimals to cents, values into native columns, null kept apart from absent |
| formats_counterexample | F2 | 7 | 42 | enum merge, overflow in both directions, text narrowing, null replaced by a legal value, inexact cents (GraphQL: first item of an empty list), sums |
| formats_lens_or_approved_loss | F3 | 3 | 18 | approved merge, wrong approval or invalid complement, lens laws |
| formats_drift_multihop | F4 | 2 | 12 | a chain through the format, drift with the expected CI exit code |
| formats_unsupported_empty | F5 | 2 | 12 | a constraint of the format that is not modeled (UNKNOWN, never PROVED; CSV: numbers rendered as text), a contradictory domain |

GraphQL SDL has no exact decimal, so its amounts are `Int` cents. GraphQL `ID` and CSV `id` columns are
the canonical identifier type, which excludes the empty string: text enters them through `cast_exact`
from a non-empty string. `case.json` and `index.json` name the format of each of these cases in `formats`.

## Holdout

Every third case of the generated order is in the holdout: 33 core cases and 40 schema format cases.
The order of the schema format cases rotates the templates from format to format, so the holdout
reaches every format.

## Run

```sh
python bench/generate.py                      # regenerate cases (deterministic)
just bench                                    # or:
cargo run --release -p contractlens-cli --bin contractlens-bench -- bench/cases --baseline --out bench/results
```

The runner exits non-zero unless: every label matches, there is no false PROVED, every reported
counterexample was validated by the interpreter, and at least 90% of eligible holdout cases are
resolved (proof or validated counterexample). Both unsupported/empty groups are not eligible and are
reported as UNKNOWN coverage instead.

## Baselines

`--baseline` adds the comparisons of §12 over the same cases, schemas and sample count:

- (a) field rename plus schema validation: each target field receives the source field it reads,
  unconverted, and the record is validated against the target schema. A mapping that converts values
  is counted as not expressible, and a defect only counts as found where the mapping is a rename.
- (b) property tests only: the seeded random tests without a solver.
- (c) the typed SMT verifier.
- (d) suggestions off and on, for the valid groups: the draft from the deterministic candidates against
  a draft that a provider may add candidates to. Both are verified under the contract of the case. The
  report gives drafts that type-check and verify, entries to edit to reach the reference mapping,
  rejected provider candidates, calls and solver time.

The provider in (d) is a fixed script inside the runner that pairs fields by position (`fake-scripted`).
It contacts nothing and sees no labels. Most cases list their source and target
fields in the same order, which suits this script, so its gain over the deterministic draft is a property of
the case set. The result is marked `harness-check`: it shows that the
comparison works and says nothing about the quality of AI suggestions.

## Latest committed run

See [`results/results.md`](results/results.md) and `results/results.json` (solver, profile and
wall time included). The number of cases in that file is the number it was recorded with. AI suggestion
quality is not measured: the provider is off by default and the benchmark is offline.

## Artifact benchmarks

```sh
just bench-parity     # contractlens-bench --runtime-parity examples bench/cases --out bench/results
just bench-compile    # contractlens-bench --compile examples --out bench/results
```

`--runtime-parity` compiles every example mapping and bench case, replays a generated corpus
(legal samples, rule-derived edges, invalid payloads, lens snapshot cases) through the Rust WASM
host, the generated Python package (`python -m unittest`) and the generated JS package
(`node --test`), and writes `results/runtime-parity.json` with `runtimeParity` per backend. It exits
3 unless every backend ran and agreed with the interpreter on 100% of the cases; the release gate
uses that exit code. A backend that cannot run (no wasmtime for Python, no Node) fails the gate
rather than being skipped.

`--compile` times a cold compile plus self-test (first load of the artifact) and a warm one per
example mapping and writes `results/compile.json` with hardware, versions and the 10 s threshold of
CL-NFR-10. Runs on other hardware record `referencePlatform: false` and do not assess the NFR; only
a run on the reference platform with `CONTRACTLENS_REFERENCE_PLATFORM=1` does.
