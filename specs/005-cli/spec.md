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
| CL-FR-31 | CLI/REST/SDK — inspect/plan/verify/compile/test/bundle/drift jobs typed scopes | covered |

## Known gaps

- Windows and macOS: the CLI (including the console cancellation handler and the doctor probes) is cross-compiled
  for `x86_64-pc-windows-gnu` in the dev image, but no CI job runs it on Windows or macOS yet (needs a CI matrix and a runner per platform).
- Cancellation kills running solver processes on Linux only; elsewhere they end at their own timeout (or receive the
  console's Ctrl-C themselves). Nothing is stored either way.
- `mapping suggest --model` is refused offline (`POLICY_DENIED`); model-backed suggestions go through the API or MCP
  with project consent. Whether the CLI should gain its own opt-in path is an open owner decision (spec §6 keeps the
  local CLI offline).
- Unknown keys in the project file's `profile:` section are still ignored; `--domain` files reject them.

Non-goals and decisions are recorded in `decisions.md`.
