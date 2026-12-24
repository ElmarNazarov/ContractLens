# Plan: Spec-driven development process

- `CONTRIBUTING.md` (engineering rules), `specs/revision-manifest.json`, `specs/approvals.md`
- `scripts/spec/requirements.py` regenerates `requirements.yaml` from the Master spec
- `scripts/spec/check.py` fails CI on unmapped/orphan IDs, missing evidence or unnamed tests
