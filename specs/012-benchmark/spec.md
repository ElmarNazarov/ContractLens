# 012-benchmark: ContractLensBench

## Scope

- 100 core cases with JSON Schema on both sides: 30 valid, 35 counterexample, 15 lens/approved loss, 10 drift/multi-hop, 10 unsupported/empty.
- 120 schema format cases in the same proportions (36, 42, 18, 12, 12): 20 each for OpenAPI, GraphQL SDL, PostgreSQL DDL, MySQL DDL, OData CSDL and typed CSV.
- A stratified holdout of every third case (33 + 40). Labels come from construction, not from running ContractLens.
- Baselines over the same cases: field rename plus schema validation, property tests only, the verifier, and suggestions off and on with a scripted local provider (a harness check).

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-39 | GA — proof soundness and differential benchmark, all supported scope, signed artifacts, docs/setup | implemented |
| CL-NFR-05 | No false PROVED on curated counterexample/unsupported/empty domain suite; negative controls | verified |
| CL-NFR-06 | Witness interpreter validates 100% reported COUNTEREXAMPLE; solver-specific malformed/undecodable result UNKNOWN | verified |
| CL-NFR-08 | At least 90% of eligible restricted synthetic transformation obligations resolved proof or validated counterexample within locked budget; report unknown | verified |

## Known gaps

- CL-FR-39: GA needs maintainer acceptance, release signing keys and an independent clean-install run.
- The quality of AI suggestions is not measured: comparison (d) runs with a scripted provider only.
- The human pilot of spec §12 (three independent integration cases) has not been run.

## Performance measurements

This folder owns the harness that measures the numeric targets of CL-NFR-07 (001-core-semantics),
CL-NFR-10 and CL-NFR-11 (004-compiler-bundles), CL-NFR-15 (006-server-api) and CL-NFR-21
(011-deploy-ci). The requirements stay with those folders. No measurement on the reference machine
is recorded yet.

Non-goals and decisions are recorded in `decisions.md`.
