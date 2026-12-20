# Test plan: ContractLensBench

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

## Strategy

- `contractlens-bench` over `bench/cases` with the locked holdout; the run fails on any false PROVED or unreplayed counterexample.
- Every supported schema format has positive and negative cases (`formats_*` groups, 20 per format).
- `cargo test -p contractlens-cli --bin contractlens-bench` covers the rename baseline and the suggestion comparison, including rejection of untrusted provider output.
- Negative controls are part of the corpus (labels from construction, not from running ContractLens).
- Performance harness: unit tests cover the statistics, the profile and machine checks, the verdicts and the refusal to certify (`crates/cli/src/bin/perf`), and the queue fairness check (`bench/perf/fairness.test.mjs`); `scripts/perf.sh --smoke` runs every part.

## Requirements and their acceptance tests

| Requirement | Kind | Acceptance tests (spec §19) | Where the tests live |
|---|---|---|---|
| CL-FR-39 | acceptance | CL-T-34 | `bench/results/results.json`; `crates/compile/tests/artifacts.rs`; `README.md` |
| CL-NFR-05 | gate / measurement | — | `bench/results/results.json`; `crates/cli/src/bin/bench.rs`; `crates/verify/tests/soundness.rs` |
| CL-NFR-06 | gate / measurement | — | `bench/results/results.json`; `crates/verify/tests/verify.rs` |
| CL-NFR-08 | gate / measurement | — | `bench/results/results.json` |

Acceptance tests owned by another feature folder but required here: CL-T-34 (specs/011-deploy-ci).

## Contracts

- Case format (`bench/cases/*`)
- Results (`bench/results/results.json`)
- Performance results (`bench/perf/results/results.json`, format `contractlens.perf/v1`)
