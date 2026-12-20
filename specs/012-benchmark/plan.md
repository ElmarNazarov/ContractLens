# Plan: ContractLensBench

- `bench/generate.py`, `bench/cases`, `crates/cli/src/bin/bench.rs`, `crates/cli/src/bin/bench/baselines.rs`, `bench/results`
- Performance harness: `scripts/perf.sh` runs `crates/cli/src/bin/perf` (fixtures, in-process
  measurements, report) and the drivers in `bench/perf` (generated packages, HTTP load)
