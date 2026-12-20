# ContractLensBench

100 labelled mapping cases for checking the verifier against ground truth fixed by construction
(spec §12). `generate.py` writes the cases deterministically; labels describe the structure of each
case (for example "two enum values map to one target value while the source enum is preserved"),
never the output of ContractLens.

| Family | Cases | What it checks |
|---|---|---|
| valid | 30 | renames, enum permutations, widening, exact cents: must be `verified` |
| counterexample | 35 | enum merges, overflow, narrowing, inexact decimals, lost list items, combined inputs |
| lens_or_approved_loss | 15 | approved equivalences, wrong equivalences, lens laws, invalid complements |
| drift_multihop | 10 | lossy hops in a chain, schema drift with the expected CI exit code |
| unsupported_empty | 10 | outside the fragment (UNKNOWN, never PROVED), contradictory domains |

Every third case of each family is in the holdout (33 cases).

## Run

```sh
python bench/generate.py                      # regenerate cases (deterministic)
just bench                                    # or:
cargo run --release -p contractlens-cli --bin contractlens-bench -- bench/cases --baseline --out bench/results
```

The runner exits non-zero unless: every label matches, there is no false PROVED, every reported
counterexample was validated by the interpreter, and at least 90% of eligible holdout cases are
resolved (proof or validated counterexample). `--baseline` also runs property tests alone (no
solver) for comparison.

## Latest committed run

See [`results/results.md`](results/results.md) and `results/results.json` (solver, profile and
wall time included). AI suggestion quality is not part of the run: the provider is off by default
and the benchmark is offline.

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
