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
   `python scripts/spec/check.py`. Public contract changes regenerate `schemas/openapi.json`
   (`python scripts/gen-openapi.py`) in the same change (SD-04).
5. **Open a pull request** with the template filled in. CI must pass; a maintainer reviews the
   semantics. Agents and CI never stand in for that review (SD-08).

## Local checks

```sh
just image          # once
just lint           # rustfmt and clippy -D warnings (and ruff for Python)
just test           # Rust workspace
just e2e            # CLI end to end over all examples
just py-test        # MCP, AI worker, Python SDK
just web            # web UI tests and build
just bench          # ContractLensBench, must report zero false PROVED
just spec-check     # requirement traceability gate
```

On Windows, Rust commands run through `./scripts/dcargo.ps1 <cargo args>`.

## Rules that are easy to break

- Never turn an UNKNOWN, a timeout or an empirical pass into PROVED.
- Never weaken a benchmark label or threshold to make a run pass; fix the cause or record the gap.
- Missing and null are different values. Decimals are exact.
- No secrets in fixtures, prompts, logs or artifacts.
- Benchmark numbers in docs come from a committed run (`bench/results`), not from estimates.

## Commits

Small, self-contained commits with a message that says what changed and why.
