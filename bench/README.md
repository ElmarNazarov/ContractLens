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
