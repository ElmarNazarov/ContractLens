# Feature folders

Each folder holds `spec.md` (scope and requirement IDs), `plan.md` (components), `tasks.md` (task to
evidence), `acceptance.md` (how to check it) and `decisions.md` (reversible defaults).
`scripts/spec/check.py` verifies that every requirement in the Master spec is listed in exactly the
feature that `docs/specifications/traceability.yaml` names and that its evidence exists.

These folders were written alongside the implementation rather than strictly before it; that
deviation from SD-03 is recorded in the traceability matrix.
