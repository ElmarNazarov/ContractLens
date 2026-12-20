# Review checklist: Plugins

> Written after the implementation, to close the SD-03 artifact gap. It is not backdated and does not claim the feature was planned this way before coding.
> Master spec revision: sha256 65e3b1f30f2f. Current status and evidence live in
> `docs/specifications/traceability.yaml` (`python scripts/spec/check.py --rtm md`).

Ticked items were checked against the repository on the date above; open items name the RTM entry that
tracks them. Ticking an item is not acceptance (constitution §9).

## Consistency

- [x] Every requirement listed in `spec.md` is assigned to this folder in the RTM (`check.py`).
- [x] Every requirement has a task row in `tasks.md` and a row in `test-plan.md` (`check.py`).
- [x] FR entries list the acceptance tests of spec §19 (`check.py`).
- [x] No known conflict between the Master spec and the implementation (see `analyze.md`).

## Privacy and security

- [x] Plugins run import-free in the artifact sandbox and see only the schema bytes they import or
  the operand of the operation.
- [x] Threats for this area are listed in `docs/threat-model.md` with a verification test ID or an explicit residual risk.

## Completeness

- [x] Positive, negative, missing-information and denial cases are named in `test-plan.md`.
- [x] CL-FR-35: schema-import and runtime-adapter plugins, contract suite, server installation.

## Measurability

- [x] This folder has no numeric NFR target; its acceptance is pass/fail evidence.
