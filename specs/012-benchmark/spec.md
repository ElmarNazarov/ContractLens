# 012-benchmark: ContractLensBench

## Scope

100 labelled cases (30 valid, 35 counterexample, 15 lens/approved loss, 10 drift/multi-hop, 10 unsupported/empty) with a stratified holdout; labels come from construction, not from running ContractLens.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-39 | GA — proof soundness and differential benchmark, all supported scope, signed artifacts, docs/setup | implemented |
| CL-NFR-05 | No false PROVED on curated counterexample/unsupported/empty domain suite; negative controls | verified |
| CL-NFR-06 | Witness interpreter validates 100% reported COUNTEREXAMPLE; solver-specific malformed/undecodable result UNKNOWN | verified |
| CL-NFR-08 | At least 90% of eligible restricted synthetic transformation obligations resolved proof or validated counterexample within locked budget; report unknown | verified |

## Known gaps

- CL-FR-39: GA needs maintainer acceptance, release signing keys and an independent clean-install run.

## Performance measurements

This folder owns the harness that measures the numeric targets of CL-NFR-07 (001-core-semantics),
CL-NFR-10 and CL-NFR-11 (004-compiler-bundles), CL-NFR-15 (006-server-api) and CL-NFR-21
(011-deploy-ci). The requirements stay with those folders. No measurement on the reference machine
is recorded yet.

Non-goals and decisions are recorded in `decisions.md`.
