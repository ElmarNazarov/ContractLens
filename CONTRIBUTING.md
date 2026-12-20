# Contributing

ContractLens follows spec-driven development (Master spec §16). The short version:

1. **Find the requirement.** Every change maps to an ID in
   [`docs/specifications/requirements.yaml`](docs/specifications/requirements.yaml) and to a feature
   folder in [`specs/`](specs). Behaviour changes that the spec does not describe need an RFC in
   [`docs/rfcs/`](docs/rfcs) first (SD-10).
2. **Write the failing test first** for algorithms, security checks, state machines, data integrity
   and bug fixes (SD-05). Cover the positive case, the negative case, missing information and denial.
3. **Implement**, keeping the interpreter the reference semantics: anything the SMT encoder, the WASM
   runtime or the wrappers do must match it (differential tests).
4. **Update evidence.** Add the test to `docs/specifications/traceability.yaml`; run
   `python scripts/spec/check.py` (after a Master spec change, rerun the evidence, then
   `python scripts/spec/check.py --stamp`). Changes of the API, the document formats or the MCP tools
   regenerate `schemas/` (`just contracts`) in the same change; review that diff (SD-04).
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

## Rules that are easy to break

- Never turn an UNKNOWN, a timeout or an empirical pass into PROVED.
- Never weaken a benchmark label or threshold to make a run pass; fix the cause or record the gap.
- Missing and null are different values. Decimals are exact.
- No secrets in fixtures, prompts, logs or artifacts.
- Benchmark numbers in docs come from a committed run (`bench/results`), not from estimates.

## Commits

Small, self-contained commits with a message that says what changed and why.
