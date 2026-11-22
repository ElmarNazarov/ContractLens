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
