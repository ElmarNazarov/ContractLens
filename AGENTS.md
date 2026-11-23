# Instructions for coding agents

These rules apply to any AI agent working in this repository (SD-11).

## Scope and authority

- Work only within the task you were given. Do not create remote repositories, pull requests,
  releases, tags or deployments unless a maintainer explicitly asked for that specific action.
- Never fabricate approvals, reviews, benchmark numbers or test results. Do not mark traceability
  entries as accepted; acceptance belongs to the maintainer.
- Never send secrets, customer schemas or sample data to external services.

## Source of truth

- Behaviour comes from `docs/specifications/technical-specification.md`, the feature folders in
  `specs/`, and the tests. If they disagree, stop and report the conflict instead of picking one.
- Requirement IDs are stable; reference them in commits and in `traceability.yaml`.

## How to build and test

- Rust: `./scripts/dcargo.ps1 <cargo args>` (Windows) or `cargo` inside `contractlens-dev:local`.
  Host builds are not the reference platform.
- Before you finish: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  the tests of every crate you touched, `bash scripts/e2e.sh`, `python scripts/spec/check.py`.
- Changing the verifier or encoder: also run `just bench`; zero false PROVED and 100% validated
  counterexamples are hard requirements.

## Semantics you must preserve

- Missing is not null. Decimals are exact scaled integers.
- Every counterexample shown to a user was replayed by the interpreter.
- Unsupported constructs produce UNKNOWN, with empirical results reported separately.
- Approvals, equivalences and domain rules weaken a contract only through an explicit, reviewed
  change; repair suggestions are never applied automatically.
