# ContractLensBench

226 labelled mapping cases for checking the verifier against ground truth fixed by construction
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

## Null keywords: 6 cases

Whether a field accepts `null` follows from all of its keywords together and from the definitions they
refer to. Group `null_keywords`, each template once in JSON Schema and once in OpenAPI 3.0:

| ID | What it checks |
|---|---|
| N1 | null accepted only through `$ref` reaches a target that refuses it: counterexample |
| N2 | the target type accepts null and its enum does not: counterexample |
| N3 | the source type accepts null and its enum does not: `verified` |

## Holdout

Every third case of the generated order is in the holdout: 33 core cases, 40 schema format cases and 2
null keyword cases.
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

## Performance targets

```sh
just perf             # scripts/perf.sh: every part, writes bench/perf/results
just perf --smoke     # a few samples of every part, only checks the harness
```

Measures the numeric targets of spec §5 and judges them in `results.json` and `results.md`:

| Requirement | Measured | Judged |
|---|---|---|
| CL-NFR-07 | `check` of a generated 1000-node mapping, in `preserve_selected` and `bijective` mode | p95 of both at most 1 s |
| CL-NFR-10 | compile of all targets plus self-test for a 20-field mapping, each cold sample in a new process, then again in the same process (cached) | cold p95 at most 10 s |
| CL-NFR-11 | 1 KiB records with 20 fields and exact decimals, JSON in and out: native and WASM on up to 8 threads and on one, the generated Python and TypeScript packages with one caller | p5 of the native batches at least 10,000 records/s; the others are published, not judged |
| CL-NFR-15 | metadata reads of 50 clients without pauses while rounds of 20 small verification jobs of three projects run | p95 at most 500 ms, no errors, all jobs admitted and finished, no project starved by the burst of another |
| CL-NFR-21 | RPO and RTO from the report of a restore drill (`PERF_RESTORE_REPORT`, `PERF_BACKUP_INTERVAL_S`) | RPO (backup interval plus backup duration) at most 15 min, RTO at most 2 h, drill checks passed |

Solver time is reported on its own. Percentiles are nearest-rank, after a warm-up; fewer than 20
samples give no verdict. All inputs are generated from the seed recorded in the results.

Run it on an idle machine. The report records CPU, memory, container limits, OS, tool versions, the
effective build profile, and load before and after. A result is certified only when the machine has
8 vCPU and 32 GiB (container limits count) and was idle before and after; on any other machine
pass and fail hold for that machine only. CL-NFR-15 and CL-NFR-21 are never certified by this
script, because it cannot check the cluster or the machine of the drill. The build uses the `release`
and `wasm` profiles of `Cargo.toml` in `target/perf`; if cargo used other settings, nothing is
measured or written. `scripts/perf.sh` lists the environment variables and exit codes.
