# 005-cli: Command line interface

## Scope

`contractlens` covers init, doctor, schema inspect, mapping suggest (deterministic, offline), check, plan, verify,
counterexample, results, test, fixtures export, compile, generate, compose, drift, gate and bundle
(export/verify/replay/keygen), with stable exit codes: 0 ok, 2 invalid/policy, 3 violation, 4 inconclusive,
5 infrastructure, 128+n cancelled by signal n (130 SIGINT, 143 SIGTERM). The reference is `docs/cli.md`; every
command named there and in the README is checked by `crates/cli/tests/surface.rs::every_documented_command_exists`.

## Requirements

| ID | Requirement | Status |
|---|---|---|
| CL-FR-31 | CLI/REST/SDK — inspect/plan/verify/compile/test/bundle/drift jobs typed scopes | verified |

## Known gaps

None recorded in the RTM.

None recorded in the RTM.

Non-goals and decisions are recorded in `decisions.md`.
