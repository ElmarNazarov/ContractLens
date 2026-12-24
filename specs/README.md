# Feature folders

Each folder holds `spec.md` (scope and requirement IDs), `plan.md` (components), `tasks.md` (task to
evidence), `acceptance.md` (how to check it) and `decisions.md` (reversible defaults).
`scripts/spec/check.py` verifies that every requirement is listed in exactly the
feature that `specs/traceability.yaml` names and that its evidence exists.

At the top level, `requirements.yaml` holds the ID and text of every requirement, `traceability.yaml` its
status and evidence, `approvals.md` the maintainer's approvals, and `revision-manifest.json` the digests of
the internal documents behind them (see [CONTRIBUTING](../CONTRIBUTING.md#the-master-spec)).

These folders were written alongside the implementation rather than strictly before it; that
deviation from SD-03 is recorded in the traceability matrix.
