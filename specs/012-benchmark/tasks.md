# Tasks: ContractLensBench

| Task | Requirement | Verification |
|---|---|---|
| Implement and test CL-FR-39 | CL-FR-39 | `bench/results/results.json`; `crates/compile/tests/artifacts.rs::bundles_are_signed_and_tamper_evident`; `README.md` |
| Implement and test CL-NFR-05 | CL-NFR-05 | `bench/results/results.json`; `crates/cli/src/bin/bench.rs` |
| Implement and test CL-NFR-06 | CL-NFR-06 | `bench/results/results.json`; `crates/verify/tests/verify.rs::status_collision_is_a_validated_counterexample` |
| Implement and test CL-NFR-08 | CL-NFR-08 | `bench/results/results.json` |
| Run `just perf` on the reference machine and commit `bench/perf/results` | CL-NFR-07, CL-NFR-10, CL-NFR-11, CL-NFR-15, CL-NFR-21 | open; harness: `scripts/perf.sh`, `crates/cli/src/bin/perf/report.rs` |
