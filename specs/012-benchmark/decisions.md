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

## D-012-01: Schema format cases are separate groups

The 100 core cases and their holdout stay unchanged, so results remain comparable. The schema format
cases follow them in groups named `formats_*` with the proportions of spec §12 and the same holdout rule
(every third case of the generated order). Templates rotate from format to format, because a fixed
order would put the same templates of the same formats in the holdout.

## D-012-02: Identifiers and text in format cases

GraphQL `ID` and CSV `id` import as the canonical identifier type. An identifier is never empty and text
does not become one implicitly (CL-T-11), so the JSON side of these cases declares `minLength: 1` and
uses `cast_exact`. With a plain string on the JSON side a bijective label would be wrong: the empty
string has no preimage.

## D-012-03: What the rename baseline may claim

Baseline (a) copies fields without conversion. A validation failure counts as a found defect only when
every output of the mapping is a copied field. In the other cases the failure shows a missing conversion,
so they are reported as not expressible instead of as detections or false alarms.

## D-012-04: Suggestions off and on

The comparison uses the trust rules of the server for provider output: requested targets only, offered
evidence only, no declared loss, each candidate type-checked on its own, exact deterministic candidates
never displaced. The provider is a script inside the runner, so the run stays offline and repeatable. The
result is labelled `harness-check`; a claim about a model needs a recorded run with that model.

## D-012-05: Benchmark guide (CL-FR-39, CL-NFR-22)

[`docs/guides/benchmark.md`](../../docs/guides/benchmark.md) explains how to reproduce and read a run.
It repeats no measured numbers; those live only in `bench/results`.

## D-012-06: Null keyword cases are a separate group

They follow the other 220 cases, so the labels and the holdout of those stay unchanged. The group has its
own name: the baseline comparisons cover the `valid` and `counterexample` groups, whose proportions follow
spec §12.
