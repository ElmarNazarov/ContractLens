# Reproduce the benchmark

ContractLensBench is a set of labelled mappings that checks the verifier against answers fixed in
advance. Use this page to run it yourself and to read the result. Recorded numbers live only in
[`bench/results/results.md`](../../bench/results/results.md); this page repeats none of them.

## What the cases are

[`bench/generate.py`](../../bench/generate.py) writes every case under `bench/cases/`. The label of
a case comes from how the case is built, never from what ContractLens answered. For example, a
mapping that sends two enum values to one target value while the source enum is declared preserved
is labelled as a counterexample. The families and their sizes are listed in
[`bench/README.md`](../../bench/README.md).

A case is one directory:

| File | Content |
|---|---|
| `case.json` | id, category, whether it is in the holdout, the expected verdict and obligations |
| `mapping.yaml` (or several, for a chain) | the mapping under test |
| schema files, `contractlens.yaml` | the source and target schemas and the project file |

## Run it

You need the toolchain image from the [install guide](install.md). From the repository root:

```sh
just bench
```

This builds the runner in release mode and writes `bench/results/results.json` and
`bench/results/results.md`, replacing the recorded files. To keep them, choose another directory:

```sh
cargo run --release --locked -p contractlens-cli --bin contractlens-bench -- \
  bench/cases --baseline --out /tmp/bench-results
```

`--baseline` also runs property tests without the solver on every case, for comparison.

To check that the committed cases are the ones the generator writes:

```sh
python bench/generate.py
git diff --exit-code bench/cases
```

The runner needs a solver. Without one it prints a message and exits 5 instead of reporting numbers.

## Read the result

| Metric | Meaning | Required |
|---|---|---|
| label agreement | cases whose observed verdict and obligations match the label | all |
| false PROVED | cases where an obligation was `PROVED`, or the mapping `verified`, against its label | 0 |
| validated counterexamples | counterexamples the interpreter reproduced, out of those reported | all |
| holdout resolved (eligible) | holdout cases that ended in a proof or a validated counterexample | at least 90% |
| inconclusive cases | cases whose verdict is `inconclusive` | no threshold |
| wall time | duration of the whole run on that machine | no threshold |
| property tests only | counterexample cases found by random inputs without a solver | no threshold |

Cases of the `unsupported_empty` family are not eligible for the holdout rate, because the correct
answer for them is not a proof.

| Exit code | Meaning |
|---|---|
| 0 | every required row above holds |
| 3 | at least one does not |
| 5 | no solver is configured |

`results.json` holds the same summary, the solver version, the proof profile and one row per case.
Start there when a case fails: compare `expect` with `observed`.

## What it does not show

- The cases are synthetic and small. Agreement on them is not a claim about your schemas.
- Wall time depends on the machine. Compare times only between runs on the same one.
- Inconclusive is a correct answer for a mapping outside the
  [certified fragment](../proof-scope.md#outside-the-certified-fragment-always-unknown).
- The holdout is chosen by position within each family, and the cases are public. It guards against
  tuning to single cases, not against knowing them.
- Suggestions from a model provider are not measured.

## Adapter benchmarks

Two more runs check the compiled adapters instead of the proofs:

```sh
just bench-parity     # the WASM host, the Python package and the JS package against the interpreter
just bench-compile    # time of a cold and a warm compile for every example mapping
```

`bench-parity` exits 3 unless every backend ran and agreed on every case. `bench-compile` records the
hardware it ran on and assesses the 10 second target only on the reference platform.

## Change a case

Edit `bench/generate.py`, regenerate, and explain the label by the construction of the case. Never
change a label or a threshold to make a run pass; see [`CONTRIBUTING.md`](../../CONTRIBUTING.md).
