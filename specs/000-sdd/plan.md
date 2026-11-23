# Plan: Spec-driven development process

- `.specify/memory/constitution.md`, `AGENTS.md`, `CONTRIBUTING.md`
- `scripts/spec/requirements.py` regenerates `requirements.yaml` from the Master spec
- `scripts/spec/check.py` fails CI on unmapped/orphan IDs, missing evidence or unnamed tests
