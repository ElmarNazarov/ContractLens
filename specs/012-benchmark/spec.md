# 012-benchmark: ContractLensBench

## Scope

100 labelled cases (30 valid, 35 counterexample, 15 lens/approved loss, 10 drift/multi-hop, 10 unsupported/empty) with a stratified holdout; labels come from construction, not from running ContractLens.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-39 | GA — proof soundness and differential benchmark, all supported scope, signed artifacts, docs/setup | partial |
| CL-NFR-05 | No false PROVED on curated counterexample/unsupported/empty domain suite; negative controls | covered |
| CL-NFR-06 | Witness interpreter validates 100% reported COUNTEREXAMPLE; solver-specific malformed/undecodable result UNKNOWN | covered |
| CL-NFR-08 | At least 90% of eligible restricted synthetic transformation obligations resolved proof or validated counterexample within locked budget; report unknown | covered |

## Known gaps

- CL-FR-39: GA needs maintainer acceptance, release signing keys and an independent clean-install run.

Non-goals and decisions are recorded in `decisions.md`.
