# `contractlens` command line reference

First time? Follow [Your first mapping](guides/first-mapping.md).

The CLI is offline: it reads local schema and mapping files, runs the bounded solver and the
reference interpreter on this machine, and keeps results in the project's content-addressed
store (`.contractlens/` by default). It makes no network calls and never calls a model.

Global options: `--json` (machine-readable output on stdout), `--project <dir|contractlens.yaml>`
and `--report <file>` (also write the JSON document, or the error, to a file, e.g. as a CI
artifact; the terminal output is unchanged). Every command has `--help`.

## Commands

| Command | What it does | Exit codes |
|---|---|---|
| `init` | create a project skeleton (`contractlens.yaml`, `schemas/`, `mappings/`) | 0, 2 (already exists) |
| `doctor` | versions and platform, the pinned solver and a solver smoke query, WASM runtime and sandbox self-test, memory, disk, proof profile, capabilities, offline note, store permissions | 0, 5 (a required check failed) |
| `schema inspect` | import a schema file and show its canonical IR, unsupported constructs and diagnostics | 0, 2 |
| `mapping suggest` | deterministic draft from names and types (review required; never an approval). `--model` is refused offline: use the API or MCP `suggest_mapping` with project consent | 0, 2 |
| `check` | parse and type-check a mapping | 0, 2 |
| `plan` | the obligations a verification will check, with assumptions, legal domain and proof profile; read-only, no solver | 0, 2 |
| `verify` | verify a mapping and store the result; `--domain profile.yaml` sets proof profile bounds | 0, 3, 4, 5 |
| `counterexample` | the interpreter-validated witnesses of a stored result (solver or empirical; never an unconfirmed solver candidate) | 0 (none), 3 |
| `results` | list stored results | 0 |
| `test` | fixtures and the WASM-vs-interpreter differential test | 0, 3 |
| `fixtures export` | validated witnesses as versioned regression fixtures | 0, 2 |
| `compile` | compile an adapter (wasm, python, typescript, all); needs a current `verified` result unless `--allow-unverified` | 0, 2, 5 |
| `generate` | host wrappers (alias of compile for python/typescript) | 0, 2, 5 |
| `compose` | verify a multi-hop composition | 0, 3, 4, 5 |
| `drift` | semantic diff of two schema revisions, optionally against a mapping | 0, 3, 4 |
| `gate` | CI gate on a stored result | 0, 3, 4 |
| `plugin inspect/test` | for plugin authors and operators: identity, capabilities and digest of a plugin; its [contract suite](guides/plugin-adapters.md#contract-suite) | 0, 2, 3 (a check failed) |
| `bundle export/verify/replay/keygen` | signed contract bundles; `replay` re-runs the proofs with the local solver | 0, 2, 3, 5 |

## Exit codes (§17.1)

| Code | Meaning |
|---|---|
| 0 | operation completed as expected (not a universal safety claim) |
| 2 | invalid input, policy violation or blocked operation (`INVALID_INPUT`, `POLICY_DENIED`, `APPROVAL_REQUIRED`, `CONFLICT`, `RESOURCE_LIMIT`) |
| 3 | a validated violation or known failed condition (counterexample, TESTED_FAIL, breaking drift, invalid bundle) |
| 4 | inconclusive, unsupported or unapproved (UNKNOWN obligations, narrowed proof scope, strict gate on a stale or unknown result) |
| 5 | infrastructure error (`INTERNAL_ERROR`): solver unavailable, WASM runtime missing, file system |
| 128 + n | cancelled by signal n: 130 for SIGINT or Ctrl-C, 143 for SIGTERM, Ctrl-Break or a closed console (`CANCELLED`) |

### Without a solver

`verify` and `compose` still store and print the honest result (every proof obligation
UNKNOWN, `solver: none`, plus any empirical results) and then exit 5 with
`INTERNAL_ERROR: solver unavailable`. A verdict decided without the solver keeps its code: a
validated empirical violation exits 3. `--allow-no-solver` marks an intended empirical-only run,
which exits 4. A solver that runs but answers unknown or times out is exit 4. `bundle replay`
refuses to run without the solver (exit 5): re-running the proofs is its purpose.

### Cancellation

SIGINT (Ctrl-C) and SIGTERM, and on Windows Ctrl-C, Ctrl-Break and closing the console, set a
flag that the verifier checks between obligations. Running solver processes are killed (on
Linux; elsewhere they are bounded by their own timeout and receive the console's Ctrl-C
themselves). Nothing is stored: a write already in progress completes, a cancelled result is
never written. The process exits 128 + n; a second signal skips the 5 second grace period.

## Proof profile files (`--domain`)

YAML or JSON with any of `maxVectorItems`, `timeoutMs`, `memoryMb`, `maxObligations`,
`totalBudgetMs`. Missing keys keep the project profile (`profile:` in `contractlens.yaml`, else
the defaults); unknown keys are refused with `INVALID_INPUT`, so a typo cannot fall back to a
default bound. A `maxVectorItems` below a list's declared bound narrows the proved domain: the
result is inconclusive (exit 4) and the narrowing is listed as `scope:`.

## Staleness

A stored result stands only for the exact inputs and toolchain that produced it (§8.5). `gate`
marks it stale, and `compile`/`generate`/`fixtures export` do not accept it as `verified`, when
the mapping or its schemas changed (IR digest), or when the result was produced under another
verifier semantics, by another compiler version, or with another solver name or version than
the one configured now. These are the same checks as the server's (`staleReason`). With no
solver configured, the solver comparison is skipped and the gate says so. A stale result fails
the gate under a strict policy (`--strict` or `policy.strictGate`); the default gate reports it
as stale without failing.

## CI

`deploy/ci/gitlab-ci.yml` and `deploy/ci/github-contract-gate.yml` run `verify` and `gate` for
every mapping (strict by default) and `drift` for every changed schema, and keep the JSON
documents in `contractlens-report/` as artifacts. They never change thresholds or policy.
