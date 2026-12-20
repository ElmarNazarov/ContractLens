# Decisions: ContractLensBench

Reversible defaults chosen during implementation (D0). Architecture decisions live in `docs/adr/`.

- Throughput (CL-NFR-11) is judged on the p5 batch, compile time (CL-NFR-10) on the cold p95: the
  spec names no percentile, and these are the strict readings.
- The fair queue of CL-NFR-15 is checked by order, not by a time limit: a burst of 14 jobs in one
  project must not be served completely before the jobs two other projects submit right after it.
- Performance results are certified only on 8 vCPU and 32 GiB, idle before and after, with the
  build profiles of `Cargo.toml`. No option overrides this. The cluster of CL-NFR-15 and the machine
  of a restore drill (CL-NFR-21) cannot be checked by the harness, so those are never certified by it.
- The effective build profile is read from the compiler command lines that cargo prints, so an
  override is found wherever it was set.
- Worst-case RPO is the backup interval plus the duration of one backup.

## D-012-01: Benchmark guide (CL-FR-39, CL-NFR-22)

[`docs/guides/benchmark.md`](../../docs/guides/benchmark.md) explains how to reproduce and read a run.
It repeats no measured numbers; those live only in `bench/results`.
