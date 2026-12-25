# Contributing

ContractLens follows spec-driven development. The short version:

1. **Find the requirement.** Every change maps to an ID in
   [`specs/requirements.yaml`](specs/requirements.yaml) and to a feature
   folder in [`specs/`](specs). Behaviour changes that they do not describe need an RFC in
   [`docs/rfcs/`](docs/rfcs) first (SD-10).
2. **Write the failing test first** for algorithms, security checks, state machines, data integrity
   and bug fixes (SD-05). Cover the positive case, the negative case, missing information and denial.
3. **Implement**, keeping the interpreter the reference semantics: anything the SMT encoder, the WASM
   runtime or the wrappers do must match it (differential tests).
4. **Update evidence.** Add the test to `specs/traceability.yaml`; run
   `python scripts/spec/check.py` (maintainers, after a Master spec change: rerun the evidence, then
   `python scripts/spec/check.py --stamp`). Changes of the API, the document formats or the MCP tools
   regenerate `schemas/` (`just contracts`) in the same change; review that diff (SD-04).

   `just contract-compat` lists every breaking change of those contracts since the latest release or,
   before the first one, since `main`; CI fails on them. Keep v1 additive. An intended break goes into
   [`specs/contract-breaks.json`](specs/contract-breaks.json) with the exact finding and a reason, and is
   reviewed like code. Remove the entry when the check reports it as unused, which is as soon as the base
   contains the change.
5. **Open a pull request** with the template filled in. CI must pass; a maintainer reviews the
   semantics. Agents and CI never stand in for that review (SD-08).

## Local checks

```sh
just image          # once
just lint           # rustfmt and clippy -D warnings, inside the image
just py-lint        # ruff and mypy --strict for the Python packages (uv sync --frozen first)
just test           # Rust workspace, wrapper tests required (CONTRACTLENS_REQUIRE_WRAPPER_TESTS=1)
just e2e            # CLI end to end over all examples
just py-test        # MCP, AI worker, Python SDK
just web            # web UI tests and build
just bench          # ContractLensBench, must report zero false PROVED
just spec-check     # requirement traceability gate
just contract-compat  # breaking changes of the published contracts
just docs-smoke     # documentation links and anchors, offline
just docs-smoke-full  # documented commands and the CLI reference, against the release build
```

On Windows, Rust commands run through `./scripts/dcargo.ps1 <cargo args>`. Python tools come from
the uv workspace: `uv sync --frozen` installs the locked versions (`uv.lock`).

CI runs with `CONTRACTLENS_REQUIRE_INTEGRATION=1`, so a test that would skip because a tool, the
database or the server binary is missing fails instead. Install the tool; do not skip the test.

A fresh CLI build answers these two before anything else:

<!-- smoke -->
```sh
contractlens --version
cd examples/status-collision && contractlens schema inspect --file schemas/accounting.schema.json
```

## The Master spec

Requirement IDs, their text and their evidence are public in [`specs/`](specs). The full technical
specification behind them (the "Master spec"; `§` numbers in code and docs refer to it) is an internal
document of the maintainers, and you do not need it to contribute. Without it, `scripts/spec/check.py`
prints `SKIPPED` with the reason for the few checks that read its text and runs all the others.
Maintainers keep a clone of the internal documents in `internal/` (ignored by git) or point
`CONTRACTLENS_INTERNAL_DIR` at one; then nothing is skipped.

If a requirement, a feature folder and a test disagree, report the conflict instead of picking one.

## Rules that are easy to break

- Never turn an UNKNOWN, a timeout or an empirical pass into PROVED.
- Never weaken a benchmark label or threshold to make a run pass; fix the cause or record the gap.
- Missing and null are different values. Decimals are exact scaled integers.
- Every counterexample shown to a user was replayed by the interpreter.
- Unsupported constructs give UNKNOWN; empirical results are reported separately.
- Approvals, equivalences and domain rules weaken a contract only through an explicit, reviewed change.
  Repair suggestions are never applied automatically.
- A change of the verifier or the encoder also runs `just bench`: zero false PROVED and 100% validated
  counterexamples are hard requirements.
- No secrets, customer schemas or real data in fixtures, prompts, logs or artifacts, and none sent to
  external services. Test data is synthetic.
- Benchmark numbers in docs come from a committed run (`bench/results`), not from estimates.

## Automated changes

The same rules apply to changes made with an AI agent or another tool (SD-11). It works only within the
task it was given and creates no pull request, release, tag or deployment unless a maintainer asked for
that action. It never invents approvals, reviews, benchmark numbers or test results, and never marks a
requirement as accepted: acceptance belongs to the maintainer.

## Commits

Small, self-contained commits with a message that says what changed and why, and the requirement IDs.
